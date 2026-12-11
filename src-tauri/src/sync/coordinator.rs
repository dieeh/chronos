use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::sync::Mutex;

use crate::models::{
    Account, AccountStatus, AppError, AppResult, Calendar, CalendarEvent,
    ConflictResolutionStrategy, EventSyncState, EventsUpdatedPayload, OutboxInstancePayload,
    OutboxOperation, ProviderType, RecurringInstanceAction, SyncOutboxItem, SyncStateKind,
    SyncStatus, SyncStatusChangedPayload,
};
use crate::providers::google::GoogleCalendarProvider;
use crate::providers::keyring_store::TokenStore;
use crate::providers::microsoft::MicrosoftGraphProvider;
use crate::providers::oauth::OAuthManager;
use crate::providers::{
    extract_retry_after_secs, is_conflict_error, sanitize_for_log, CalendarProvider,
};
use crate::sync::store::{SyncEventEmitter, SyncStore};

/// Coordinates bidirectional push-then-pull synchronization across connected accounts.
pub struct SyncCoordinator {
    store: Arc<dyn SyncStore>,
    token_store: Arc<dyn TokenStore>,
    oauth: Arc<OAuthManager>,
    emitter: Arc<dyn SyncEventEmitter>,
    google_provider: Arc<dyn CalendarProvider>,
    microsoft_provider: Arc<dyn CalendarProvider>,
    sync_mutex: Mutex<()>,
    status: RwLock<SyncStatus>,
}

impl SyncCoordinator {
    /// Creates a `SyncCoordinator` wired with production Google and Microsoft providers.
    pub fn new(
        store: Arc<dyn SyncStore>,
        token_store: Arc<dyn TokenStore>,
        oauth: Arc<OAuthManager>,
        emitter: Arc<dyn SyncEventEmitter>,
    ) -> Self {
        Self::with_providers(
            store,
            token_store,
            oauth,
            emitter,
            Arc::new(GoogleCalendarProvider::new()),
            Arc::new(MicrosoftGraphProvider::new()),
        )
    }

    /// Creates a `SyncCoordinator` with explicit provider implementations (useful for testing).
    pub fn with_providers(
        store: Arc<dyn SyncStore>,
        token_store: Arc<dyn TokenStore>,
        oauth: Arc<OAuthManager>,
        emitter: Arc<dyn SyncEventEmitter>,
        google_provider: Arc<dyn CalendarProvider>,
        microsoft_provider: Arc<dyn CalendarProvider>,
    ) -> Self {
        let initial_pending = store.count_pending_outbox().unwrap_or(0);
        Self {
            store,
            token_store,
            oauth,
            emitter,
            google_provider,
            microsoft_provider,
            sync_mutex: Mutex::new(()),
            status: RwLock::new(SyncStatus {
                state: SyncStateKind::Idle,
                pending_outbox_count: initial_pending,
                last_sync_at: None,
                active_account_id: None,
                message: None,
            }),
        }
    }

    /// Returns a snapshot of the current synchronization status.
    pub fn get_status(&self) -> SyncStatus {
        self.status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_and_emit_status(&self, next: SyncStatus) {
        {
            let mut guard = self.status.write().unwrap_or_else(|e| e.into_inner());
            *guard = next.clone();
        }
        self.emitter
            .emit_sync_status(SyncStatusChangedPayload { status: next });
    }

    fn provider_for(&self, provider: ProviderType) -> Option<&Arc<dyn CalendarProvider>> {
        match provider {
            ProviderType::Google => Some(&self.google_provider),
            ProviderType::Microsoft => Some(&self.microsoft_provider),
            ProviderType::Local => None,
        }
    }

    /// Runs a serialized bidirectional sync (push outbox -> pull deltas) for all remote
    /// accounts or a single specified account.
    pub async fn sync_now(&self, account_id: Option<String>) -> AppResult<SyncStatus> {
        let _sync_guard = self.sync_mutex.lock().await;

        let settings = self.store.get_settings()?;
        let accounts: Vec<Account> = match account_id {
            Some(ref id) => match self.store.get_account(id)? {
                Some(acc) => vec![acc],
                None => return Err(AppError::NotFound(format!("Account not found: {id}"))),
            },
            None => self.store.list_accounts()?,
        };

        let remote_accounts: Vec<Account> = accounts
            .into_iter()
            .filter(|a| a.provider != ProviderType::Local)
            .collect();

        let previous_last_sync = self.get_status().last_sync_at;
        let pending_count = self.store.count_pending_outbox().unwrap_or(0);

        self.set_and_emit_status(SyncStatus {
            state: SyncStateKind::Syncing,
            pending_outbox_count: pending_count,
            last_sync_at: previous_last_sync.clone(),
            active_account_id: None,
            message: Some("Synchronizing calendars...".into()),
        });

        let mut affected_calendar_ids: HashSet<String> = HashSet::new();
        let mut affected_event_ids: HashSet<String> = HashSet::new();
        let mut had_errors = false;
        let mut last_error_msg: Option<String> = None;
        let mut last_outbox_error: Option<String> = None;

        for account in remote_accounts {
            self.set_and_emit_status(SyncStatus {
                state: SyncStateKind::Syncing,
                pending_outbox_count: self.store.count_pending_outbox().unwrap_or(0),
                last_sync_at: previous_last_sync.clone(),
                active_account_id: Some(account.id.clone()),
                message: Some(format!("Syncing {}", account.email)),
            });

            match self
                .sync_single_account(
                    &account,
                    settings.conflict_strategy,
                    &mut affected_calendar_ids,
                    &mut affected_event_ids,
                )
                .await
            {
                Ok(outbox_err) => {
                    if outbox_err.is_some() {
                        last_outbox_error = outbox_err;
                    }
                }
                Err(err) => {
                    let safe_err = sanitize_for_log(&err.to_string(), 240);
                    tracing::error!(
                        account_id = %account.id,
                        provider = %account.provider.as_str(),
                        error = %safe_err,
                        "Account sync failed"
                    );
                    had_errors = true;
                    last_error_msg = Some(safe_err);
                }
            }
        }

        if !affected_event_ids.is_empty() || !affected_calendar_ids.is_empty() {
            self.emitter.emit_events_updated(EventsUpdatedPayload {
                calendar_ids: affected_calendar_ids.into_iter().collect(),
                affected_event_ids: affected_event_ids.into_iter().collect(),
                reason: "sync".into(),
            });
        }

        let final_pending = self.store.count_pending_outbox().unwrap_or(0);
        let final_status = SyncStatus {
            state: if had_errors {
                SyncStateKind::Error
            } else {
                SyncStateKind::Idle
            },
            pending_outbox_count: final_pending,
            last_sync_at: if had_errors {
                previous_last_sync
            } else {
                Some(Utc::now().to_rfc3339())
            },
            active_account_id: None,
            message: last_error_msg.or(last_outbox_error),
        };

        self.set_and_emit_status(final_status.clone());
        Ok(final_status)
    }

    async fn sync_single_account(
        &self,
        account: &Account,
        conflict_strategy: ConflictResolutionStrategy,
        affected_calendar_ids: &mut HashSet<String>,
        affected_event_ids: &mut HashSet<String>,
    ) -> AppResult<Option<String>> {
        let Some(provider) = self.provider_for(account.provider).cloned() else {
            return Ok(None);
        };

        let access_token = match self
            .oauth
            .get_valid_access_token(account.provider, &account.id, self.token_store.as_ref())
            .await
        {
            Ok(token) => token,
            Err(AppError::Auth(msg)) => {
                let _ = self.store.update_account_status(
                    &account.id,
                    AccountStatus::AuthRequired,
                    account.last_sync_at.clone(),
                    Some(msg.clone()),
                );
                return Err(AppError::Auth(msg));
            }
            Err(err) => {
                let _ = self.store.update_account_status(
                    &account.id,
                    AccountStatus::Error,
                    account.last_sync_at.clone(),
                    Some(err.to_string()),
                );
                return Err(err);
            }
        };

        self.store.update_account_status(
            &account.id,
            AccountStatus::Syncing,
            account.last_sync_at.clone(),
            None,
        )?;

        // Phase 1: Push pending local mutations from the outbox.
        let last_outbox_error = match self
            .push_outbox_for_account(
                account,
                provider.as_ref(),
                &access_token,
                conflict_strategy,
                affected_calendar_ids,
                affected_event_ids,
            )
            .await
        {
            Ok(outbox_err) => outbox_err,
            Err(err) => {
                let status = if matches!(err, AppError::Auth(_)) {
                    AccountStatus::AuthRequired
                } else {
                    AccountStatus::Error
                };
                let _ = self.store.update_account_status(
                    &account.id,
                    status,
                    account.last_sync_at.clone(),
                    Some(err.to_string()),
                );
                return Err(err);
            }
        };

        // Phase 2: Pull remote calendars and incremental event deltas.
        if let Err(err) = self
            .pull_deltas_for_account(
                account,
                provider.as_ref(),
                &access_token,
                conflict_strategy,
                affected_calendar_ids,
                affected_event_ids,
            )
            .await
        {
            let status = if matches!(err, AppError::Auth(_)) {
                AccountStatus::AuthRequired
            } else {
                AccountStatus::Error
            };
            let _ = self.store.update_account_status(
                &account.id,
                status,
                account.last_sync_at.clone(),
                Some(err.to_string()),
            );
            return Err(err);
        }

        let now = Utc::now().to_rfc3339();
        self.store.update_account_status(
            &account.id,
            AccountStatus::Connected,
            Some(now),
            last_outbox_error.clone(),
        )?;

        Ok(last_outbox_error)
    }

    async fn push_outbox_for_account(
        &self,
        account: &Account,
        provider: &dyn CalendarProvider,
        access_token: &str,
        conflict_strategy: ConflictResolutionStrategy,
        affected_calendar_ids: &mut HashSet<String>,
        affected_event_ids: &mut HashSet<String>,
    ) -> AppResult<Option<String>> {
        let outbox_items = self.store.list_pending_outbox(Some(&account.id))?;
        if outbox_items.is_empty() {
            return Ok(None);
        }

        let mut last_item_error: Option<String> = None;

        let calendars = self.store.list_calendars_for_account(&account.id)?;
        let calendar_map: HashMap<String, Calendar> = calendars
            .into_iter()
            .map(|c| (c.id.clone(), c))
            .collect();

        for item in outbox_items {
            if is_retry_deferred(&item) {
                continue;
            }

            let Some(calendar) = calendar_map.get(&item.calendar_id) else {
                tracing::warn!(
                    outbox_id = %item.id,
                    calendar_id = %item.calendar_id,
                    "Target calendar no longer exists locally; retiring stale outbox item"
                );
                self.store.mark_outbox_done(&item.id)?;
                continue;
            };

            let (target_event_id, push_outcome) = if let Ok(inst_payload) =
                serde_json::from_str::<OutboxInstancePayload>(&item.payload_json)
            {
                let target_id = inst_payload.event_id.clone();
                let outcome = self
                    .execute_instance_outbox_item(
                        account,
                        calendar,
                        &inst_payload,
                        &item,
                        provider,
                        access_token,
                    )
                    .await;
                (target_id, outcome)
            } else {
                let mut event = match self.store.get_event(&item.event_id)? {
                    Some(evt) => evt,
                    None => match serde_json::from_str::<CalendarEvent>(&item.payload_json) {
                        Ok(evt) => evt,
                        Err(_) if item.operation == OutboxOperation::Delete => CalendarEvent {
                            id: item.event_id.clone(),
                            calendar_id: item.calendar_id.clone(),
                            account_id: item.account_id.clone(),
                            remote_id: item.remote_id.clone(),
                            ical_uid: None,
                            etag: None,
                            title: String::new(),
                            description: None,
                            location: None,
                            start_utc: item.created_at.clone(),
                            end_utc: item.created_at.clone(),
                            original_timezone: None,
                            is_all_day: false,
                            rrule: None,
                            recurrence_id: None,
                            exdates: Vec::new(),
                            status: crate::models::EventStatus::Cancelled,
                            meeting_url: None,
                            meeting_provider: None,
                            attendees: Vec::new(),
                            reminders: Vec::new(),
                            color_override: None,
                            linked_calendar_ids: vec![item.calendar_id.clone()],
                            sync_state: EventSyncState::PendingDelete,
                            local_updated_at: item.updated_at.clone(),
                            remote_updated_at: None,
                            created_at: item.created_at.clone(),
                        },
                        Err(e) => {
                            let safe_err = sanitize_for_log(&e.to_string(), 200);
                            let retry_at = compute_backoff_timestamp(item.attempts, None);
                            self.store.mark_outbox_retry(
                                &item.id,
                                &format!("Missing event and invalid outbox payload: {safe_err}"),
                                &retry_at,
                            )?;
                            continue;
                        }
                    },
                };

                // Enforce explicit calendar_id and remote_id persisted on the outbox item
                event.calendar_id = item.calendar_id.clone();
                if item.operation == OutboxOperation::Delete {
                    if let Some(ref explicit_remote_id) = item.remote_id {
                        if !explicit_remote_id.trim().is_empty() {
                            event.remote_id = Some(explicit_remote_id.clone());
                        }
                    }
                }

                let outcome = self
                    .execute_outbox_item(
                        account,
                        calendar,
                        &event,
                        &item,
                        provider,
                        access_token,
                        conflict_strategy,
                    )
                    .await;
                (event.id.clone(), outcome)
            };

            match push_outcome {
                Ok(()) => {
                    affected_calendar_ids.insert(calendar.id.clone());
                    affected_event_ids.insert(target_event_id);
                }
                Err(AppError::Auth(msg)) => {
                    return Err(AppError::Auth(msg));
                }
                Err(AppError::Validation(msg)) | Err(AppError::NotImplemented(msg)) => {
                    let safe_err = sanitize_for_log(&msg, 240);
                    tracing::warn!(
                        outbox_id = %item.id,
                        operation = ?item.operation,
                        calendar_id = %calendar.id,
                        event_id = %target_event_id,
                        error = %safe_err,
                        "Outbox item failed with non-retryable client error; retiring"
                    );
                    last_item_error = Some(safe_err);
                    self.store.mark_outbox_done(&item.id)?;
                }
                Err(err) => {
                    let retry_after_secs = extract_retry_after_secs(&err);
                    let err_msg = sanitize_for_log(&err.to_string(), 240);
                    tracing::error!(
                        outbox_id = %item.id,
                        operation = ?item.operation,
                        calendar_id = %calendar.id,
                        event_id = %target_event_id,
                        error = %err_msg,
                        "Outbox push failed; scheduling retry"
                    );
                    last_item_error = Some(err_msg.clone());
                    let retry_at = compute_backoff_timestamp(item.attempts, retry_after_secs);
                    self.store
                        .mark_outbox_retry(&item.id, &err_msg, &retry_at)?;
                }
            }
        }

        Ok(last_item_error)
    }

    async fn execute_instance_outbox_item(
        &self,
        account: &Account,
        calendar: &Calendar,
        inst_payload: &OutboxInstancePayload,
        item: &SyncOutboxItem,
        provider: &dyn CalendarProvider,
        access_token: &str,
    ) -> AppResult<()> {
        match inst_payload.instance_action {
            RecurringInstanceAction::UpdateInstance => {
                let mut ev = match self.store.get_event(&inst_payload.event_id)? {
                    Some(evt) => evt,
                    None => match inst_payload.event.clone() {
                        Some(evt) => evt,
                        None => {
                            return Err(AppError::Sync(format!(
                                "Missing event {} for recurring instance update",
                                inst_payload.event_id
                            )));
                        }
                    },
                };
                ev.calendar_id = item.calendar_id.clone();

                match provider
                    .push_update_recurring_instance(
                        account,
                        calendar,
                        &inst_payload.master_remote_id,
                        &inst_payload.original_start_utc,
                        &ev,
                        access_token,
                    )
                    .await
                {
                    Ok(res) => {
                        self.store.mark_event_synced(
                            &ev.id,
                            Some(res.remote_id),
                            res.etag,
                            res.remote_updated_at,
                        )?;
                        self.store.mark_outbox_done(&item.id)?;
                        Ok(())
                    }
                    Err(AppError::NotFound(_)) => {
                        match provider
                            .push_create_event(account, calendar, &ev, access_token)
                            .await
                        {
                            Ok(res) => {
                                self.store.mark_event_synced(
                                    &ev.id,
                                    Some(res.remote_id),
                                    res.etag,
                                    res.remote_updated_at,
                                )?;
                                self.store.mark_outbox_done(&item.id)?;
                                Ok(())
                            }
                            Err(AppError::NotFound(_)) => {
                                tracing::warn!(
                                    event_id = %ev.id,
                                    calendar_id = %calendar.id,
                                    "Remote target missing on instance recreate; retiring outbox item"
                                );
                                self.store.mark_outbox_done(&item.id)?;
                                Ok(())
                            }
                            Err(err) => Err(err),
                        }
                    }
                    Err(err) => Err(err),
                }
            }
            RecurringInstanceAction::DeleteInstance => {
                match provider
                    .push_delete_recurring_instance(
                        account,
                        calendar,
                        &inst_payload.master_remote_id,
                        &inst_payload.original_start_utc,
                        access_token,
                    )
                    .await
                {
                    Ok(()) | Err(AppError::NotFound(_)) => {
                        self.store.mark_outbox_done(&item.id)?;
                        Ok(())
                    }
                    Err(err) => Err(err),
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_outbox_item(
        &self,
        account: &Account,
        calendar: &Calendar,
        event: &CalendarEvent,
        item: &SyncOutboxItem,
        provider: &dyn CalendarProvider,
        access_token: &str,
        conflict_strategy: ConflictResolutionStrategy,
    ) -> AppResult<()> {
        match item.operation {
            OutboxOperation::Create => {
                if event
                    .remote_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_some()
                {
                    if event.sync_state == EventSyncState::Synced {
                        self.store.mark_outbox_done(&item.id)?;
                        return Ok(());
                    }
                    let res = provider
                        .push_update_event(account, calendar, event, access_token)
                        .await?;
                    self.store.mark_event_synced(
                        &event.id,
                        Some(res.remote_id),
                        res.etag,
                        res.remote_updated_at,
                    )?;
                    self.store.mark_outbox_done(&item.id)?;
                    return Ok(());
                }

                let res = provider
                    .push_create_event(account, calendar, event, access_token)
                    .await?;
                self.store.mark_event_synced(
                    &event.id,
                    Some(res.remote_id),
                    res.etag,
                    res.remote_updated_at,
                )?;
                self.store.mark_outbox_done(&item.id)?;
                Ok(())
            }
            OutboxOperation::Update => {
                if event.remote_id.is_none() {
                    let res = provider
                        .push_create_event(account, calendar, event, access_token)
                        .await?;
                    self.store.mark_event_synced(
                        &event.id,
                        Some(res.remote_id),
                        res.etag,
                        res.remote_updated_at,
                    )?;
                    self.store.mark_outbox_done(&item.id)?;
                    return Ok(());
                }

                match provider
                    .push_update_event(account, calendar, event, access_token)
                    .await
                {
                    Ok(res) => {
                        self.store.mark_event_synced(
                            &event.id,
                            Some(res.remote_id),
                            res.etag,
                            res.remote_updated_at,
                        )?;
                        self.store.mark_outbox_done(&item.id)?;
                        Ok(())
                    }
                    Err(err) if is_conflict_error(&err) => {
                        self.resolve_push_conflict(
                            account,
                            calendar,
                            event,
                            item,
                            provider,
                            access_token,
                            conflict_strategy,
                        )
                        .await
                    }
                    Err(err) if is_recoverable_missing_or_malformed_id(&err) => {
                        tracing::warn!(
                            event_id = %event.id,
                            calendar_id = %calendar.id,
                            remote_id = ?event.remote_id,
                            error = %err,
                            "Update failed due to missing/malformed remote_id; clearing remote_id and retrying as Create"
                        );
                        self.store.clear_event_remote_id(&event.id)?;
                        let mut recreated = event.clone();
                        recreated.remote_id = None;
                        recreated.etag = None;
                        match provider
                            .push_create_event(account, calendar, &recreated, access_token)
                            .await
                        {
                            Ok(res) => {
                                self.store.mark_event_synced(
                                    &event.id,
                                    Some(res.remote_id),
                                    res.etag,
                                    res.remote_updated_at,
                                )?;
                                self.store.mark_outbox_done(&item.id)?;
                                Ok(())
                            }
                            Err(AppError::NotFound(_)) => {
                                tracing::warn!(
                                    event_id = %event.id,
                                    calendar_id = %calendar.id,
                                    "Remote calendar missing when recreating deleted event; retiring outbox item"
                                );
                                self.store.mark_outbox_done(&item.id)?;
                                Ok(())
                            }
                            Err(err) => Err(err),
                        }
                    }
                    Err(err) => Err(err),
                }
            }
            OutboxOperation::Delete => {
                if event
                    .remote_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
                {
                    self.store.mark_outbox_done(&item.id)?;
                    return Ok(());
                }
                match provider
                    .push_delete_event(account, calendar, event, access_token)
                    .await
                {
                    Ok(()) | Err(AppError::NotFound(_)) => {
                        self.store.mark_outbox_done(&item.id)?;
                        Ok(())
                    }
                    Err(err) if is_recoverable_missing_or_malformed_id(&err) => {
                        tracing::warn!(
                            event_id = %event.id,
                            calendar_id = %calendar.id,
                            remote_id = ?event.remote_id,
                            error = %err,
                            "Delete target remote_id malformed or already absent; retiring outbox item"
                        );
                        self.store.mark_outbox_done(&item.id)?;
                        Ok(())
                    }
                    Err(err) => Err(err),
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_push_conflict(
        &self,
        account: &Account,
        calendar: &Calendar,
        event: &CalendarEvent,
        item: &SyncOutboxItem,
        provider: &dyn CalendarProvider,
        access_token: &str,
        strategy: ConflictResolutionStrategy,
    ) -> AppResult<()> {
        let prefer_local = match strategy {
            ConflictResolutionStrategy::PreferLocal => true,
            ConflictResolutionStrategy::PreferRemote => false,
            ConflictResolutionStrategy::LastWriteWins => !remote_timestamp_is_newer(
                event.remote_updated_at.as_deref(),
                &event.local_updated_at,
            ),
        };

        if prefer_local {
            let mut forced = event.clone();
            forced.etag = None;
            let res = provider
                .push_update_event(account, calendar, &forced, access_token)
                .await?;
            self.store.mark_event_synced(
                &event.id,
                Some(res.remote_id),
                res.etag,
                res.remote_updated_at,
            )?;
            self.store.mark_outbox_done(&item.id)?;
        } else {
            // Reset sync state to Synced and retire the outbox item so the upcoming
            // pull phase overwrites the local copy with the remote state.
            self.store.mark_event_synced(
                &event.id,
                event.remote_id.clone(),
                None,
                event.remote_updated_at.clone(),
            )?;
            self.store.mark_outbox_done(&item.id)?;
        }

        Ok(())
    }

    async fn pull_deltas_for_account(
        &self,
        account: &Account,
        provider: &dyn CalendarProvider,
        access_token: &str,
        conflict_strategy: ConflictResolutionStrategy,
        affected_calendar_ids: &mut HashSet<String>,
        affected_event_ids: &mut HashSet<String>,
    ) -> AppResult<()> {
        let remote_calendars = provider.list_calendars(account, access_token).await?;
        for rcal in &remote_calendars {
            let saved_cal = self.store.upsert_remote_calendar(rcal)?;
            affected_calendar_ids.insert(saved_cal.id);
        }

        let stored_calendars = self.store.list_calendars_for_account(&account.id)?;
        for cal in stored_calendars {
            if cal.remote_id.is_none() {
                continue;
            }

            let mut delta = match provider.pull_events(account, &cal, access_token).await {
                Ok(delta) => delta,
                Err(AppError::Auth(msg)) => return Err(AppError::Auth(msg)),
                Err(err) => {
                    tracing::error!(
                        account_id = %account.id,
                        calendar_id = %cal.id,
                        calendar_name = %cal.name,
                        error = %sanitize_for_log(&err.to_string(), 240),
                        "Failed to pull events for calendar; continuing with remaining calendars"
                    );
                    continue;
                }
            };
            if delta.full_resync_required {
                self.store
                    .update_calendar_sync_token(&cal.id, None, None)?;
                let mut cal_reset = cal.clone();
                cal_reset.sync_token = None;
                delta = match provider
                    .pull_events(account, &cal_reset, access_token)
                    .await
                {
                    Ok(delta) => delta,
                    Err(AppError::Auth(msg)) => return Err(AppError::Auth(msg)),
                    Err(err) => {
                        tracing::error!(
                            account_id = %account.id,
                            calendar_id = %cal.id,
                            calendar_name = %cal.name,
                            error = %sanitize_for_log(&err.to_string(), 240),
                            "Full resync failed for calendar; continuing with remaining calendars"
                        );
                        continue;
                    }
                };
            }

            for remote_id in &delta.deleted_remote_ids {
                if let Some(existing) =
                    self.store.find_event_by_remote_id(&account.id, remote_id)?
                {
                    if existing.sync_state != EventSyncState::Synced
                        && conflict_strategy == ConflictResolutionStrategy::PreferLocal
                    {
                        continue;
                    }
                }
                if let Some(deleted_id) =
                    self.store.soft_delete_by_remote_id(&account.id, remote_id)?
                {
                    affected_calendar_ids.insert(cal.id.clone());
                    affected_event_ids.insert(deleted_id);
                }
            }

            for remote_event in delta.upserted_events {
                let Some(remote_id) = remote_event.remote_id.as_deref() else {
                    continue;
                };

                if let Some(existing) =
                    self.store.find_event_by_remote_id(&account.id, remote_id)?
                {
                    if existing.sync_state != EventSyncState::Synced {
                        let apply_remote = match conflict_strategy {
                            ConflictResolutionStrategy::PreferLocal => false,
                            ConflictResolutionStrategy::PreferRemote => true,
                            ConflictResolutionStrategy::LastWriteWins => {
                                remote_timestamp_is_newer(
                                    remote_event.remote_updated_at.as_deref(),
                                    &existing.local_updated_at,
                                )
                            }
                        };
                        if !apply_remote {
                            continue;
                        }
                    }

                    let mut merged = remote_event;
                    merged.id = existing.id;
                    merged.color_override = existing.color_override;
                    let saved = self.store.upsert_remote_event(&merged)?;
                    affected_calendar_ids.insert(cal.id.clone());
                    affected_event_ids.insert(saved.id);
                } else {
                    let saved = self.store.upsert_remote_event(&remote_event)?;
                    affected_calendar_ids.insert(cal.id.clone());
                    affected_event_ids.insert(saved.id);
                }
            }

            if delta.next_sync_token.is_some() {
                self.store.update_calendar_sync_token(
                    &cal.id,
                    delta.next_sync_token,
                    cal.etag.clone(),
                )?;
            }
        }

        Ok(())
    }
}

/// Spawns a background Tokio task that runs `sync_now(None)` at the configured interval.
pub fn spawn_periodic_sync(
    coordinator: Arc<SyncCoordinator>,
) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        loop {
            let interval_secs = coordinator
                .store
                .get_settings()
                .map(|s| s.sync_interval_secs)
                .unwrap_or(300)
                .max(30);
            tokio::time::sleep(Duration::from_secs(interval_secs)).await;
            let _ = coordinator.sync_now(None).await;
        }
    })
}

fn is_recoverable_missing_or_malformed_id(err: &AppError) -> bool {
    match err {
        AppError::NotFound(_) => true,
        AppError::Sync(msg) | AppError::Validation(msg) => {
            let lower = msg.to_ascii_lowercase();
            lower.contains("errorinvalididmalformed")
                || lower.contains("invalididmalformed")
                || lower.contains("erroritemnotfound")
                || lower.contains("http 404")
                || lower.contains("http 410")
        }
        _ => false,
    }
}

fn is_retry_deferred(item: &SyncOutboxItem) -> bool {
    let Some(ref retry_str) = item.next_retry_at else {
        return false;
    };
    let Ok(retry_at) = DateTime::parse_from_rfc3339(retry_str) else {
        return false;
    };
    retry_at.with_timezone(&Utc) > Utc::now()
}

fn compute_backoff_timestamp(attempts: i32, retry_after_secs: Option<u64>) -> String {
    let exp = (attempts.max(0) as u32).min(6);
    let base = (30_i64 * 2_i64.pow(exp)).min(3600);
    let jitter_max = (base / 5).max(1);
    let jitter: i64 = rand::Rng::gen_range(&mut rand::thread_rng(), 0..=jitter_max);
    let base_with_jitter = (base + jitter).min(3600);
    let min_retry = retry_after_secs
        .map(|s| i64::try_from(s).unwrap_or(3600))
        .unwrap_or(0);
    let delay_secs = base_with_jitter.max(min_retry).min(3600);
    (Utc::now() + chrono::Duration::seconds(delay_secs)).to_rfc3339()
}

fn remote_timestamp_is_newer(remote_updated_at: Option<&str>, local_updated_at: &str) -> bool {
    let Some(remote_raw) = remote_updated_at else {
        return false;
    };
    match (
        DateTime::parse_from_rfc3339(remote_raw),
        DateTime::parse_from_rfc3339(local_updated_at),
    ) {
        (Ok(r), Ok(l)) => r.with_timezone(&Utc) > l.with_timezone(&Utc),
        _ => remote_raw > local_updated_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AppSettings, EventStatus};
    use crate::providers::keyring_store::{InMemoryTokenStore, StoredTokens};
    use crate::providers::oauth::OAuthConfig;
    use crate::providers::{conflict_error, BoxFuture, RemoteDeltaResult, RemotePushResult};
    use std::sync::Mutex as StdMutex;

    struct MockSyncStore {
        accounts: StdMutex<HashMap<String, Account>>,
        calendars: StdMutex<HashMap<String, Calendar>>,
        events: StdMutex<HashMap<String, CalendarEvent>>,
        outbox: StdMutex<Vec<SyncOutboxItem>>,
        settings: StdMutex<AppSettings>,
    }

    impl MockSyncStore {
        fn new(settings: AppSettings) -> Self {
            Self {
                accounts: StdMutex::new(HashMap::new()),
                calendars: StdMutex::new(HashMap::new()),
                events: StdMutex::new(HashMap::new()),
                outbox: StdMutex::new(Vec::new()),
                settings: StdMutex::new(settings),
            }
        }
    }

    impl SyncStore for MockSyncStore {
        fn list_accounts(&self) -> AppResult<Vec<Account>> {
            Ok(self.accounts.lock().expect("lock").values().cloned().collect())
        }

        fn get_account(&self, account_id: &str) -> AppResult<Option<Account>> {
            Ok(self.accounts.lock().expect("lock").get(account_id).cloned())
        }

        fn upsert_account(&self, account: &Account) -> AppResult<()> {
            self.accounts
                .lock()
                .expect("lock")
                .insert(account.id.clone(), account.clone());
            Ok(())
        }

        fn update_account_status(
            &self,
            account_id: &str,
            status: AccountStatus,
            last_sync_at: Option<String>,
            last_error: Option<String>,
        ) -> AppResult<()> {
            if let Some(acc) = self.accounts.lock().expect("lock").get_mut(account_id) {
                acc.status = status;
                acc.last_sync_at = last_sync_at;
                acc.last_error = last_error;
            }
            Ok(())
        }

        fn list_calendars_for_account(&self, account_id: &str) -> AppResult<Vec<Calendar>> {
            Ok(self
                .calendars
                .lock()
                .expect("lock")
                .values()
                .filter(|c| c.account_id == account_id)
                .cloned()
                .collect())
        }

        fn upsert_remote_calendar(&self, calendar: &Calendar) -> AppResult<Calendar> {
            let mut guard = self.calendars.lock().expect("lock");
            let entry = guard.entry(calendar.id.clone()).or_insert_with(|| calendar.clone());
            entry.name = calendar.name.clone();
            entry.color = calendar.color.clone();
            entry.remote_id = calendar.remote_id.clone();
            Ok(entry.clone())
        }

        fn update_calendar_sync_token(
            &self,
            calendar_id: &str,
            sync_token: Option<String>,
            etag: Option<String>,
        ) -> AppResult<()> {
            if let Some(cal) = self.calendars.lock().expect("lock").get_mut(calendar_id) {
                cal.sync_token = sync_token;
                cal.etag = etag;
            }
            Ok(())
        }

        fn get_event(&self, event_id: &str) -> AppResult<Option<CalendarEvent>> {
            Ok(self.events.lock().expect("lock").get(event_id).cloned())
        }

        fn find_event_by_remote_id(
            &self,
            account_id: &str,
            remote_id: &str,
        ) -> AppResult<Option<CalendarEvent>> {
            Ok(self
                .events
                .lock()
                .expect("lock")
                .values()
                .find(|e| e.account_id == account_id && e.remote_id.as_deref() == Some(remote_id))
                .cloned())
        }

        fn upsert_remote_event(&self, event: &CalendarEvent) -> AppResult<CalendarEvent> {
            self.events
                .lock()
                .expect("lock")
                .insert(event.id.clone(), event.clone());
            Ok(event.clone())
        }

        fn mark_event_synced(
            &self,
            event_id: &str,
            remote_id: Option<String>,
            etag: Option<String>,
            remote_updated_at: Option<String>,
        ) -> AppResult<()> {
            if let Some(evt) = self.events.lock().expect("lock").get_mut(event_id) {
                evt.sync_state = EventSyncState::Synced;
                evt.remote_id = remote_id;
                evt.etag = etag;
                evt.remote_updated_at = remote_updated_at;
            }
            Ok(())
        }

        fn clear_event_remote_id(&self, event_id: &str) -> AppResult<()> {
            if let Some(evt) = self.events.lock().expect("lock").get_mut(event_id) {
                evt.remote_id = None;
                evt.etag = None;
                evt.sync_state = EventSyncState::PendingCreate;
            }
            Ok(())
        }

        fn soft_delete_by_remote_id(
            &self,
            account_id: &str,
            remote_id: &str,
        ) -> AppResult<Option<String>> {
            let mut guard = self.events.lock().expect("lock");
            let found_id = guard
                .values()
                .find(|e| e.account_id == account_id && e.remote_id.as_deref() == Some(remote_id))
                .map(|e| e.id.clone());
            if let Some(ref id) = found_id {
                guard.remove(id);
            }
            Ok(found_id)
        }

        fn list_pending_outbox(&self, account_id: Option<&str>) -> AppResult<Vec<SyncOutboxItem>> {
            Ok(self
                .outbox
                .lock()
                .expect("lock")
                .iter()
                .filter(|item| account_id.map(|id| item.account_id == id).unwrap_or(true))
                .cloned()
                .collect())
        }

        fn count_pending_outbox(&self) -> AppResult<usize> {
            Ok(self.outbox.lock().expect("lock").len())
        }

        fn mark_outbox_done(&self, outbox_id: &str) -> AppResult<()> {
            self.outbox
                .lock()
                .expect("lock")
                .retain(|item| item.id != outbox_id);
            Ok(())
        }

        fn mark_outbox_retry(
            &self,
            outbox_id: &str,
            error: &str,
            next_retry_at: &str,
        ) -> AppResult<()> {
            let mut guard = self.outbox.lock().expect("lock");
            if let Some(item) = guard.iter_mut().find(|i| i.id == outbox_id) {
                item.attempts += 1;
                item.last_error = Some(error.to_string());
                item.next_retry_at = Some(next_retry_at.to_string());
            }
            Ok(())
        }

        fn get_settings(&self) -> AppResult<AppSettings> {
            Ok(self.settings.lock().expect("lock").clone())
        }
    }

    struct RecordingEmitter {
        events_updated: StdMutex<Vec<EventsUpdatedPayload>>,
        statuses: StdMutex<Vec<SyncStatusChangedPayload>>,
    }

    impl RecordingEmitter {
        fn new() -> Self {
            Self {
                events_updated: StdMutex::new(Vec::new()),
                statuses: StdMutex::new(Vec::new()),
            }
        }
    }

    impl SyncEventEmitter for RecordingEmitter {
        fn emit_events_updated(&self, payload: EventsUpdatedPayload) {
            self.events_updated.lock().expect("lock").push(payload);
        }

        fn emit_sync_status(&self, payload: SyncStatusChangedPayload) {
            self.statuses.lock().expect("lock").push(payload);
        }

        fn emit_auth_completed(&self, _payload: crate::models::AuthCompletedPayload) {}
    }

    struct MockProvider {
        provider_type: ProviderType,
        calendars: Vec<Calendar>,
        deltas: StdMutex<Vec<RemoteDeltaResult>>,
        create_result: StdMutex<Option<AppResult<RemotePushResult>>>,
        update_results: StdMutex<Vec<AppResult<RemotePushResult>>>,
        update_instance_results: StdMutex<Vec<AppResult<RemotePushResult>>>,
        delete_instance_results: StdMutex<Vec<AppResult<()>>>,
        log: StdMutex<Vec<String>>,
    }

    impl MockProvider {
        fn new(provider_type: ProviderType, calendars: Vec<Calendar>) -> Self {
            Self {
                provider_type,
                calendars,
                deltas: StdMutex::new(Vec::new()),
                create_result: StdMutex::new(None),
                update_results: StdMutex::new(Vec::new()),
                update_instance_results: StdMutex::new(Vec::new()),
                delete_instance_results: StdMutex::new(Vec::new()),
                log: StdMutex::new(Vec::new()),
            }
        }
    }

    impl CalendarProvider for MockProvider {
        fn provider_type(&self) -> ProviderType {
            self.provider_type
        }

        fn list_calendars<'a>(
            &'a self,
            _account: &'a Account,
            _access_token: &'a str,
        ) -> BoxFuture<'a, AppResult<Vec<Calendar>>> {
            Box::pin(async move {
                self.log.lock().expect("lock").push("list_calendars".into());
                Ok(self.calendars.clone())
            })
        }

        fn pull_events<'a>(
            &'a self,
            _account: &'a Account,
            _calendar: &'a Calendar,
            _access_token: &'a str,
        ) -> BoxFuture<'a, AppResult<RemoteDeltaResult>> {
            Box::pin(async move {
                self.log.lock().expect("lock").push("pull_events".into());
                let mut guard = self.deltas.lock().expect("lock");
                if guard.is_empty() {
                    Ok(RemoteDeltaResult::default())
                } else {
                    Ok(guard.remove(0))
                }
            })
        }

        fn push_create_event<'a>(
            &'a self,
            _account: &'a Account,
            _calendar: &'a Calendar,
            _event: &'a CalendarEvent,
            _access_token: &'a str,
        ) -> BoxFuture<'a, AppResult<RemotePushResult>> {
            Box::pin(async move {
                self.log
                    .lock()
                    .expect("lock")
                    .push("push_create_event".into());
                self.create_result
                    .lock()
                    .expect("lock")
                    .take()
                    .unwrap_or_else(|| {
                        Ok(RemotePushResult {
                            remote_id: "remote-created-1".into(),
                            etag: Some("\"v1\"".into()),
                            remote_updated_at: Some("2026-12-11T12:00:00Z".into()),
                            meeting_url: None,
                            meeting_provider: None,
                        })
                    })
            })
        }

        fn push_update_event<'a>(
            &'a self,
            _account: &'a Account,
            _calendar: &'a Calendar,
            event: &'a CalendarEvent,
            _access_token: &'a str,
        ) -> BoxFuture<'a, AppResult<RemotePushResult>> {
            Box::pin(async move {
                self.log.lock().expect("lock").push(format!(
                    "push_update_event:etag={}",
                    event.etag.as_deref().unwrap_or("none")
                ));
                let mut guard = self.update_results.lock().expect("lock");
                if guard.is_empty() {
                    Ok(RemotePushResult {
                        remote_id: event.remote_id.clone().unwrap_or_default(),
                        etag: Some("\"v2\"".into()),
                        remote_updated_at: Some("2026-12-11T13:00:00Z".into()),
                        meeting_url: None,
                        meeting_provider: None,
                    })
                } else {
                    guard.remove(0)
                }
            })
        }

        fn push_delete_event<'a>(
            &'a self,
            _account: &'a Account,
            _calendar: &'a Calendar,
            _event: &'a CalendarEvent,
            _access_token: &'a str,
        ) -> BoxFuture<'a, AppResult<()>> {
            Box::pin(async move {
                self.log
                    .lock()
                    .expect("lock")
                    .push("push_delete_event".into());
                Ok(())
            })
        }

        fn push_update_recurring_instance<'a>(
            &'a self,
            _account: &'a Account,
            _calendar: &'a Calendar,
            master_remote_id: &'a str,
            original_start_utc: &'a str,
            _event: &'a CalendarEvent,
            _access_token: &'a str,
        ) -> BoxFuture<'a, AppResult<RemotePushResult>> {
            Box::pin(async move {
                self.log.lock().expect("lock").push(format!(
                    "push_update_recurring_instance:{master_remote_id}:{original_start_utc}"
                ));
                let mut guard = self.update_instance_results.lock().expect("lock");
                if guard.is_empty() {
                    Ok(RemotePushResult {
                        remote_id: format!("{master_remote_id}_occ_1"),
                        etag: Some("\"occ-v1\"".into()),
                        remote_updated_at: Some("2026-12-11T14:00:00Z".into()),
                        meeting_url: None,
                        meeting_provider: None,
                    })
                } else {
                    guard.remove(0)
                }
            })
        }

        fn push_delete_recurring_instance<'a>(
            &'a self,
            _account: &'a Account,
            _calendar: &'a Calendar,
            master_remote_id: &'a str,
            original_start_utc: &'a str,
            _access_token: &'a str,
        ) -> BoxFuture<'a, AppResult<()>> {
            Box::pin(async move {
                self.log.lock().expect("lock").push(format!(
                    "push_delete_recurring_instance:{master_remote_id}:{original_start_utc}"
                ));
                let mut guard = self.delete_instance_results.lock().expect("lock");
                if guard.is_empty() {
                    Ok(())
                } else {
                    guard.remove(0)
                }
            })
        }
    }

    fn sample_account(id: &str, provider: ProviderType) -> Account {
        Account {
            id: id.into(),
            provider,
            email: "user@example.com".into(),
            display_name: "User".into(),
            avatar_url: None,
            status: AccountStatus::Connected,
            last_sync_at: None,
            last_error: None,
            created_at: "2026-12-01T00:00:00Z".into(),
        }
    }

    fn sample_calendar(id: &str, account_id: &str, provider: ProviderType) -> Calendar {
        Calendar {
            id: id.into(),
            account_id: account_id.into(),
            provider,
            remote_id: Some("primary".into()),
            name: "Primary".into(),
            color: "#0A84FF".into(),
            is_visible: true,
            is_primary: true,
            is_read_only: false,
            timezone: Some("UTC".into()),
            sync_token: None,
            etag: None,
        }
    }

    fn sample_event(
        id: &str,
        cal_id: &str,
        acc_id: &str,
        remote_id: Option<&str>,
        sync_state: EventSyncState,
        local_updated_at: &str,
    ) -> CalendarEvent {
        CalendarEvent {
            id: id.into(),
            calendar_id: cal_id.into(),
            account_id: acc_id.into(),
            remote_id: remote_id.map(ToString::to_string),
            ical_uid: None,
            etag: Some("\"v1\"".into()),
            title: "Local Event".into(),
            description: None,
            location: None,
            start_utc: "2026-12-11T10:00:00Z".into(),
            end_utc: "2026-12-11T11:00:00Z".into(),
            original_timezone: Some("UTC".into()),
            is_all_day: false,
            rrule: None,
            recurrence_id: None,
            exdates: vec![],
            status: EventStatus::Confirmed,
            meeting_url: None,
            meeting_provider: None,
            attendees: vec![],
            reminders: vec![],
            color_override: None,
            linked_calendar_ids: vec![cal_id.into()],
            sync_state,
            local_updated_at: local_updated_at.into(),
            remote_updated_at: None,
            created_at: "2026-12-10T00:00:00Z".into(),
        }
    }

    #[tokio::test]
    async fn sync_coordinator_executes_push_then_pull_and_persists_sync_token() {
        let store = Arc::new(MockSyncStore::new(AppSettings::default()));
        let token_store = Arc::new(InMemoryTokenStore::new());
        let emitter = Arc::new(RecordingEmitter::new());
        let oauth = Arc::new(OAuthManager::new(OAuthConfig::default()));

        let acc = sample_account("google:user@example.com", ProviderType::Google);
        let cal = sample_calendar("cal-g-1", &acc.id, ProviderType::Google);
        let local_evt = sample_event(
            "evt-local-1",
            &cal.id,
            &acc.id,
            None,
            EventSyncState::PendingCreate,
            "2026-12-11T09:00:00Z",
        );

        store.upsert_account(&acc).expect("upsert acc");
        store.upsert_remote_calendar(&cal).expect("upsert cal");
        store.upsert_remote_event(&local_evt).expect("upsert evt");
        store.outbox.lock().expect("lock").push(SyncOutboxItem {
            id: "ob-1".into(),
            account_id: acc.id.clone(),
            calendar_id: cal.id.clone(),
            event_id: local_evt.id.clone(),
            remote_id: None,
            operation: OutboxOperation::Create,
            payload_json: "{}".into(),
            attempts: 0,
            max_attempts: 5,
            last_error: None,
            next_retry_at: None,
            created_at: "2026-12-11T09:00:00Z".into(),
            updated_at: "2026-12-11T09:00:00Z".into(),
        });

        token_store
            .save_tokens(
                &acc.id,
                &StoredTokens {
                    access_token: "valid-token".into(),
                    refresh_token: Some("refresh".into()),
                    expires_at_utc: Some((Utc::now() + chrono::Duration::hours(1)).to_rfc3339()),
                },
            )
            .expect("save token");

        let mut remote_pulled = sample_event(
            "evt-remote-new",
            &cal.id,
            &acc.id,
            Some("g-remote-99"),
            EventSyncState::Synced,
            "2026-12-11T12:00:00Z",
        );
        remote_pulled.title = "Pulled Meeting".into();

        let google_mock = Arc::new(MockProvider::new(ProviderType::Google, vec![cal.clone()]));
        google_mock.deltas.lock().expect("lock").push(RemoteDeltaResult {
            upserted_events: vec![remote_pulled],
            deleted_remote_ids: vec![],
            next_sync_token: Some("sync-tok-2".into()),
            full_resync_required: false,
        });
        let ms_mock = Arc::new(MockProvider::new(ProviderType::Microsoft, vec![]));

        let coordinator = SyncCoordinator::with_providers(
            store.clone(),
            token_store,
            oauth,
            emitter.clone(),
            google_mock.clone(),
            ms_mock,
        );

        let status = coordinator.sync_now(None).await.expect("sync_now");
        assert_eq!(status.state, SyncStateKind::Idle);
        assert_eq!(status.pending_outbox_count, 0);

        let log = google_mock.log.lock().expect("lock");
        assert_eq!(
            *log,
            vec!["push_create_event", "list_calendars", "pull_events"]
        );

        let updated_local = store.get_event("evt-local-1").expect("get").expect("some");
        assert_eq!(updated_local.sync_state, EventSyncState::Synced);
        assert_eq!(updated_local.remote_id.as_deref(), Some("remote-created-1"));

        assert!(store
            .find_event_by_remote_id(&acc.id, "g-remote-99")
            .expect("find")
            .is_some());

        let cals = store.list_calendars_for_account(&acc.id).expect("cals");
        assert_eq!(cals[0].sync_token.as_deref(), Some("sync-tok-2"));
        assert_eq!(emitter.events_updated.lock().expect("lock").len(), 1);
    }

    #[tokio::test]
    async fn transient_push_failure_preserves_outbox_with_backoff() {
        let store = Arc::new(MockSyncStore::new(AppSettings::default()));
        let token_store = Arc::new(InMemoryTokenStore::new());
        let emitter = Arc::new(RecordingEmitter::new());
        let oauth = Arc::new(OAuthManager::new(OAuthConfig::default()));

        let acc = sample_account("google:u@test", ProviderType::Google);
        let cal = sample_calendar("cal-1", &acc.id, ProviderType::Google);
        let evt = sample_event(
            "evt-1",
            &cal.id,
            &acc.id,
            None,
            EventSyncState::PendingCreate,
            "2026-12-11T09:00:00Z",
        );

        store.upsert_account(&acc).expect("acc");
        store.upsert_remote_calendar(&cal).expect("cal");
        store.upsert_remote_event(&evt).expect("evt");
        store.outbox.lock().expect("lock").push(SyncOutboxItem {
            id: "ob-fail".into(),
            account_id: acc.id.clone(),
            calendar_id: cal.id.clone(),
            event_id: evt.id.clone(),
            remote_id: None,
            operation: OutboxOperation::Create,
            payload_json: "{}".into(),
            attempts: 0,
            max_attempts: 5,
            last_error: None,
            next_retry_at: None,
            created_at: "2026-12-11T09:00:00Z".into(),
            updated_at: "2026-12-11T09:00:00Z".into(),
        });

        token_store
            .save_tokens(
                &acc.id,
                &StoredTokens {
                    access_token: "valid-token".into(),
                    refresh_token: None,
                    expires_at_utc: Some((Utc::now() + chrono::Duration::hours(1)).to_rfc3339()),
                },
            )
            .expect("tok");

        let google_mock = Arc::new(MockProvider::new(ProviderType::Google, vec![cal.clone()]));
        *google_mock.create_result.lock().expect("lock") =
            Some(Err(AppError::Network("503 Service Unavailable".into())));
        let ms_mock = Arc::new(MockProvider::new(ProviderType::Microsoft, vec![]));

        let coordinator = SyncCoordinator::with_providers(
            store.clone(),
            token_store,
            oauth,
            emitter,
            google_mock,
            ms_mock,
        );

        let status = coordinator.sync_now(None).await.expect("sync");
        assert_eq!(status.pending_outbox_count, 1);

        let pending = store.list_pending_outbox(Some(&acc.id)).expect("outbox");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].attempts, 1);
        assert!(pending[0].next_retry_at.is_some());
        assert!(pending[0]
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("503"));
    }

    #[tokio::test]
    async fn conflict_resolution_handles_push_412_and_pull_lww() {
        let settings = AppSettings {
            conflict_strategy: ConflictResolutionStrategy::PreferLocal,
            ..AppSettings::default()
        };

        let store = Arc::new(MockSyncStore::new(settings));
        let token_store = Arc::new(InMemoryTokenStore::new());
        let emitter = Arc::new(RecordingEmitter::new());
        let oauth = Arc::new(OAuthManager::new(OAuthConfig::default()));

        let acc = sample_account("ms:u1", ProviderType::Microsoft);
        let cal = sample_calendar("cal-ms-1", &acc.id, ProviderType::Microsoft);
        let mut evt = sample_event(
            "evt-conflict",
            &cal.id,
            &acc.id,
            Some("ms-remote-1"),
            EventSyncState::PendingUpdate,
            "2026-12-11T15:00:00Z",
        );
        evt.title = "Local Edited Title".into();

        store.upsert_account(&acc).expect("acc");
        store.upsert_remote_calendar(&cal).expect("cal");
        store.upsert_remote_event(&evt).expect("evt");
        store.outbox.lock().expect("lock").push(SyncOutboxItem {
            id: "ob-upd".into(),
            account_id: acc.id.clone(),
            calendar_id: cal.id.clone(),
            event_id: evt.id.clone(),
            remote_id: Some("ms-remote-1".into()),
            operation: OutboxOperation::Update,
            payload_json: "{}".into(),
            attempts: 0,
            max_attempts: 5,
            last_error: None,
            next_retry_at: None,
            created_at: "2026-12-11T15:00:00Z".into(),
            updated_at: "2026-12-11T15:00:00Z".into(),
        });

        token_store
            .save_tokens(
                &acc.id,
                &StoredTokens {
                    access_token: "valid-token".into(),
                    refresh_token: None,
                    expires_at_utc: Some((Utc::now() + chrono::Duration::hours(1)).to_rfc3339()),
                },
            )
            .expect("tok");

        let ms_mock = Arc::new(MockProvider::new(ProviderType::Microsoft, vec![cal.clone()]));
        ms_mock
            .update_results
            .lock()
            .expect("lock")
            .push(Err(conflict_error(412, "ETag mismatch")));
        ms_mock.update_results.lock().expect("lock").push(Ok(RemotePushResult {
            remote_id: "ms-remote-1".into(),
            etag: Some("\"v3\"".into()),
            remote_updated_at: Some("2026-12-11T15:01:00Z".into()),
            meeting_url: None,
            meeting_provider: None,
        }));

        let coordinator = SyncCoordinator::with_providers(
            store.clone(),
            token_store,
            oauth,
            emitter,
            Arc::new(MockProvider::new(ProviderType::Google, vec![])),
            ms_mock.clone(),
        );

        coordinator.sync_now(None).await.expect("sync");
        let log = ms_mock.log.lock().expect("lock");
        assert_eq!(log[0], "push_update_event:etag=\"v1\"");
        assert_eq!(log[1], "push_update_event:etag=none");

        let synced_evt = store.get_event("evt-conflict").expect("get").expect("some");
        assert_eq!(synced_evt.sync_state, EventSyncState::Synced);
        assert_eq!(synced_evt.etag.as_deref(), Some("\"v3\""));
    }

    #[tokio::test]
    async fn pull_410_gone_triggers_token_reset_and_full_resync() {
        let store = Arc::new(MockSyncStore::new(AppSettings::default()));
        let token_store = Arc::new(InMemoryTokenStore::new());
        let emitter = Arc::new(RecordingEmitter::new());
        let oauth = Arc::new(OAuthManager::new(OAuthConfig::default()));

        let acc = sample_account("google:u2", ProviderType::Google);
        let mut cal = sample_calendar("cal-g-2", &acc.id, ProviderType::Google);
        cal.sync_token = Some("expired-token".into());

        store.upsert_account(&acc).expect("acc");
        store.upsert_remote_calendar(&cal).expect("cal");
        store
            .update_calendar_sync_token(&cal.id, Some("expired-token".into()), None)
            .expect("tok");

        token_store
            .save_tokens(
                &acc.id,
                &StoredTokens {
                    access_token: "valid-token".into(),
                    refresh_token: None,
                    expires_at_utc: Some((Utc::now() + chrono::Duration::hours(1)).to_rfc3339()),
                },
            )
            .expect("tok");

        let google_mock = Arc::new(MockProvider::new(ProviderType::Google, vec![cal.clone()]));
        {
            let mut deltas = google_mock.deltas.lock().expect("lock");
            deltas.push(RemoteDeltaResult {
                upserted_events: vec![],
                deleted_remote_ids: vec![],
                next_sync_token: None,
                full_resync_required: true,
            });
            deltas.push(RemoteDeltaResult {
                upserted_events: vec![sample_event(
                    "evt-fresh",
                    &cal.id,
                    &acc.id,
                    Some("g-fresh-1"),
                    EventSyncState::Synced,
                    "2026-12-11T16:00:00Z",
                )],
                deleted_remote_ids: vec![],
                next_sync_token: Some("fresh-sync-token".into()),
                full_resync_required: false,
            });
        }

        let coordinator = SyncCoordinator::with_providers(
            store.clone(),
            token_store,
            oauth,
            emitter,
            google_mock,
            Arc::new(MockProvider::new(ProviderType::Microsoft, vec![])),
        );

        coordinator.sync_now(None).await.expect("sync");
        let cals = store.list_calendars_for_account(&acc.id).expect("cals");
        assert_eq!(cals[0].sync_token.as_deref(), Some("fresh-sync-token"));
        assert!(store
            .find_event_by_remote_id(&acc.id, "g-fresh-1")
            .expect("find")
            .is_some());
    }

    #[tokio::test]
    async fn update_404_or_malformed_id_clears_remote_id_and_retries_as_create() {
        let store = Arc::new(MockSyncStore::new(AppSettings::default()));
        let token_store = Arc::new(InMemoryTokenStore::new());
        let emitter = Arc::new(RecordingEmitter::new());
        let oauth = Arc::new(OAuthManager::new(OAuthConfig::default()));

        let acc = sample_account("ms:u-recover", ProviderType::Microsoft);
        let cal = sample_calendar("cal-ms-recover", &acc.id, ProviderType::Microsoft);
        let evt = sample_event(
            "evt-malformed",
            &cal.id,
            &acc.id,
            Some("bad-malformed-id"),
            EventSyncState::PendingUpdate,
            "2026-12-11T17:00:00Z",
        );

        store.upsert_account(&acc).expect("acc");
        store.upsert_remote_calendar(&cal).expect("cal");
        store.upsert_remote_event(&evt).expect("evt");
        store.outbox.lock().expect("lock").push(SyncOutboxItem {
            id: "ob-malformed".into(),
            account_id: acc.id.clone(),
            calendar_id: cal.id.clone(),
            event_id: evt.id.clone(),
            remote_id: Some("bad-malformed-id".into()),
            operation: OutboxOperation::Update,
            payload_json: "{}".into(),
            attempts: 0,
            max_attempts: 5,
            last_error: None,
            next_retry_at: None,
            created_at: "2026-12-11T17:00:00Z".into(),
            updated_at: "2026-12-11T17:00:00Z".into(),
        });

        token_store
            .save_tokens(
                &acc.id,
                &StoredTokens {
                    access_token: "valid-token".into(),
                    refresh_token: None,
                    expires_at_utc: Some((Utc::now() + chrono::Duration::hours(1)).to_rfc3339()),
                },
            )
            .expect("tok");

        let ms_mock = Arc::new(MockProvider::new(ProviderType::Microsoft, vec![cal.clone()]));
        ms_mock
            .update_results
            .lock()
            .expect("lock")
            .push(Err(AppError::Sync(
                "Microsoft Graph API error HTTP 400: ErrorInvalidIdMalformed".into(),
            )));

        let coordinator = SyncCoordinator::with_providers(
            store.clone(),
            token_store,
            oauth,
            emitter,
            Arc::new(MockProvider::new(ProviderType::Google, vec![])),
            ms_mock.clone(),
        );

        let status = coordinator.sync_now(None).await.expect("sync");
        assert_eq!(status.state, SyncStateKind::Idle);
        assert_eq!(status.pending_outbox_count, 0);

        let log = ms_mock.log.lock().expect("lock");
        assert!(log.iter().any(|l| l.starts_with("push_update_event")));
        assert!(log.iter().any(|l| l == "push_create_event"));

        let recovered = store.get_event("evt-malformed").expect("get").expect("some");
        assert_eq!(recovered.sync_state, EventSyncState::Synced);
        assert_eq!(recovered.remote_id.as_deref(), Some("remote-created-1"));
    }

    #[tokio::test]
    async fn outbox_recurring_update_instance_and_not_found_fallback_to_create() {
        let store = Arc::new(MockSyncStore::new(AppSettings::default()));
        let token_store = Arc::new(InMemoryTokenStore::new());
        let emitter = Arc::new(RecordingEmitter::new());
        let oauth = Arc::new(OAuthManager::new(OAuthConfig::default()));

        let acc = sample_account("ms:u-inst", ProviderType::Microsoft);
        let cal = sample_calendar("cal-ms-inst", &acc.id, ProviderType::Microsoft);
        let mut inst_evt_1 = sample_event(
            "evt-inst-1",
            &cal.id,
            &acc.id,
            None,
            EventSyncState::PendingUpdate,
            "2026-12-11T10:00:00Z",
        );
        inst_evt_1.recurrence_id = Some("2026-12-15T10:00:00Z".into());

        let mut inst_evt_2 = sample_event(
            "evt-inst-2",
            &cal.id,
            &acc.id,
            None,
            EventSyncState::PendingUpdate,
            "2026-12-11T11:00:00Z",
        );
        inst_evt_2.recurrence_id = Some("2026-12-22T10:00:00Z".into());

        store.upsert_account(&acc).expect("acc");
        store.upsert_remote_calendar(&cal).expect("cal");
        store.upsert_remote_event(&inst_evt_1).expect("evt1");
        // Note: inst_evt_2 is NOT in store, only inside payload_json.event, to verify fallback load.

        let payload_1 = serde_json::to_string(&OutboxInstancePayload {
            instance_action: RecurringInstanceAction::UpdateInstance,
            master_remote_id: "master-ms-1".into(),
            original_start_utc: "2026-12-15T10:00:00Z".into(),
            calendar_id: cal.id.clone(),
            event_id: inst_evt_1.id.clone(),
            event: None,
        })
        .expect("serialize payload 1");

        let payload_2 = serde_json::to_string(&OutboxInstancePayload {
            instance_action: RecurringInstanceAction::UpdateInstance,
            master_remote_id: "master-ms-2".into(),
            original_start_utc: "2026-12-22T10:00:00Z".into(),
            calendar_id: cal.id.clone(),
            event_id: inst_evt_2.id.clone(),
            event: Some(inst_evt_2.clone()),
        })
        .expect("serialize payload 2");

        {
            let mut outbox = store.outbox.lock().expect("lock");
            outbox.push(SyncOutboxItem {
                id: "ob-inst-1".into(),
                account_id: acc.id.clone(),
                calendar_id: cal.id.clone(),
                event_id: inst_evt_1.id.clone(),
                remote_id: None,
                operation: OutboxOperation::Update,
                payload_json: payload_1,
                attempts: 0,
                max_attempts: 5,
                last_error: None,
                next_retry_at: None,
                created_at: "2026-12-11T10:00:00Z".into(),
                updated_at: "2026-12-11T10:00:00Z".into(),
            });
            outbox.push(SyncOutboxItem {
                id: "ob-inst-2".into(),
                account_id: acc.id.clone(),
                calendar_id: cal.id.clone(),
                event_id: inst_evt_2.id.clone(),
                remote_id: None,
                operation: OutboxOperation::Update,
                payload_json: payload_2,
                attempts: 0,
                max_attempts: 5,
                last_error: None,
                next_retry_at: None,
                created_at: "2026-12-11T11:00:00Z".into(),
                updated_at: "2026-12-11T11:00:00Z".into(),
            });
        }

        token_store
            .save_tokens(
                &acc.id,
                &StoredTokens {
                    access_token: "valid-token".into(),
                    refresh_token: None,
                    expires_at_utc: Some((Utc::now() + chrono::Duration::hours(1)).to_rfc3339()),
                },
            )
            .expect("tok");

        let ms_mock = Arc::new(MockProvider::new(ProviderType::Microsoft, vec![cal.clone()]));
        {
            let mut results = ms_mock.update_instance_results.lock().expect("lock");
            results.push(Ok(RemotePushResult {
                remote_id: "occ-ms-1".into(),
                etag: Some("\"occ-etag\"".into()),
                remote_updated_at: Some("2026-12-11T12:00:00Z".into()),
                meeting_url: None,
                meeting_provider: None,
            }));
            results.push(Err(AppError::NotFound("Occurrence missing".into())));
        }

        let coordinator = SyncCoordinator::with_providers(
            store.clone(),
            token_store,
            oauth,
            emitter,
            Arc::new(MockProvider::new(ProviderType::Google, vec![])),
            ms_mock.clone(),
        );

        let status = coordinator.sync_now(None).await.expect("sync");
        assert_eq!(status.state, SyncStateKind::Idle);
        assert_eq!(status.pending_outbox_count, 0);

        let log = ms_mock.log.lock().expect("lock");
        assert_eq!(
            log[0],
            "push_update_recurring_instance:master-ms-1:2026-12-15T10:00:00Z"
        );
        assert_eq!(
            log[1],
            "push_update_recurring_instance:master-ms-2:2026-12-22T10:00:00Z"
        );
        assert_eq!(log[2], "push_create_event");

        let synced_1 = store.get_event("evt-inst-1").expect("get").expect("some");
        assert_eq!(synced_1.sync_state, EventSyncState::Synced);
        assert_eq!(synced_1.remote_id.as_deref(), Some("occ-ms-1"));
    }

    #[tokio::test]
    async fn outbox_recurring_delete_instance_executes_and_handles_retry_on_network_error() {
        let store = Arc::new(MockSyncStore::new(AppSettings::default()));
        let token_store = Arc::new(InMemoryTokenStore::new());
        let emitter = Arc::new(RecordingEmitter::new());
        let oauth = Arc::new(OAuthManager::new(OAuthConfig::default()));

        let acc = sample_account("google:u-del", ProviderType::Google);
        let cal = sample_calendar("cal-g-del", &acc.id, ProviderType::Google);

        store.upsert_account(&acc).expect("acc");
        store.upsert_remote_calendar(&cal).expect("cal");

        let del_ok_payload = serde_json::to_string(&OutboxInstancePayload {
            instance_action: RecurringInstanceAction::DeleteInstance,
            master_remote_id: "g-master-1".into(),
            original_start_utc: "2026-12-15T10:00:00Z".into(),
            calendar_id: cal.id.clone(),
            event_id: "evt-del-1".into(),
            event: None,
        })
        .expect("serialize del ok");

        let del_err_payload = serde_json::to_string(&OutboxInstancePayload {
            instance_action: RecurringInstanceAction::DeleteInstance,
            master_remote_id: "g-master-2".into(),
            original_start_utc: "2026-12-22T10:00:00Z".into(),
            calendar_id: cal.id.clone(),
            event_id: "evt-del-2".into(),
            event: None,
        })
        .expect("serialize del err");

        {
            let mut outbox = store.outbox.lock().expect("lock");
            outbox.push(SyncOutboxItem {
                id: "ob-del-ok".into(),
                account_id: acc.id.clone(),
                calendar_id: cal.id.clone(),
                event_id: "evt-del-1".into(),
                remote_id: None,
                operation: OutboxOperation::Delete,
                payload_json: del_ok_payload,
                attempts: 0,
                max_attempts: 5,
                last_error: None,
                next_retry_at: None,
                created_at: "2026-12-11T10:00:00Z".into(),
                updated_at: "2026-12-11T10:00:00Z".into(),
            });
            outbox.push(SyncOutboxItem {
                id: "ob-del-err".into(),
                account_id: acc.id.clone(),
                calendar_id: cal.id.clone(),
                event_id: "evt-del-2".into(),
                remote_id: None,
                operation: OutboxOperation::Delete,
                payload_json: del_err_payload,
                attempts: 0,
                max_attempts: 5,
                last_error: None,
                next_retry_at: None,
                created_at: "2026-12-11T11:00:00Z".into(),
                updated_at: "2026-12-11T11:00:00Z".into(),
            });
        }

        token_store
            .save_tokens(
                &acc.id,
                &StoredTokens {
                    access_token: "valid-token".into(),
                    refresh_token: None,
                    expires_at_utc: Some((Utc::now() + chrono::Duration::hours(1)).to_rfc3339()),
                },
            )
            .expect("tok");

        let google_mock = Arc::new(MockProvider::new(ProviderType::Google, vec![cal.clone()]));
        {
            let mut results = google_mock.delete_instance_results.lock().expect("lock");
            results.push(Ok(()));
            results.push(Err(AppError::Network("503 Unavailable".into())));
        }

        let coordinator = SyncCoordinator::with_providers(
            store.clone(),
            token_store,
            oauth,
            emitter,
            google_mock.clone(),
            Arc::new(MockProvider::new(ProviderType::Microsoft, vec![])),
        );

        let status = coordinator.sync_now(None).await.expect("sync");
        assert_eq!(status.state, SyncStateKind::Idle);
        assert_eq!(status.pending_outbox_count, 1);

        let log = google_mock.log.lock().expect("lock");
        assert_eq!(
            log[0],
            "push_delete_recurring_instance:g-master-1:2026-12-15T10:00:00Z"
        );
        assert_eq!(
            log[1],
            "push_delete_recurring_instance:g-master-2:2026-12-22T10:00:00Z"
        );

        let remaining = store.list_pending_outbox(Some(&acc.id)).expect("outbox");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "ob-del-err");
        assert_eq!(remaining[0].attempts, 1);
    }

    #[tokio::test]
    async fn outbox_hardening_retires_stale_calendar_honors_429_and_makes_create_idempotent() {
        let store = Arc::new(MockSyncStore::new(AppSettings::default()));
        let token_store = Arc::new(InMemoryTokenStore::new());
        let oauth = Arc::new(OAuthManager::new(OAuthConfig::default()));
        let emitter = Arc::new(RecordingEmitter::new());

        let acc = sample_account("acc-hard", ProviderType::Google);
        let cal = sample_calendar("cal-hard", &acc.id, ProviderType::Google);
        store.upsert_account(&acc).expect("acc");
        store.upsert_remote_calendar(&cal).expect("cal");

        let already_synced = sample_event(
            "evt-idemp",
            &cal.id,
            &acc.id,
            Some("remote-existing-99"),
            EventSyncState::Synced,
            "2026-12-10T10:00:00Z",
        );
        store.upsert_remote_event(&already_synced).expect("evt1");

        let evt_429 = sample_event(
            "evt-429",
            &cal.id,
            &acc.id,
            None,
            EventSyncState::PendingCreate,
            "2026-12-10T10:02:00Z",
        );
        store.upsert_remote_event(&evt_429).expect("evt2");

        {
            let mut outbox = store.outbox.lock().expect("lock");
            outbox.push(SyncOutboxItem {
                id: "ob-missing-cal".into(),
                account_id: acc.id.clone(),
                calendar_id: "cal-deleted-locally".into(),
                event_id: "evt-missing".into(),
                remote_id: None,
                operation: OutboxOperation::Update,
                payload_json: "{}".into(),
                attempts: 0,
                max_attempts: 5,
                last_error: None,
                next_retry_at: None,
                created_at: "2026-12-10T10:00:00Z".into(),
                updated_at: "2026-12-10T10:00:00Z".into(),
            });
            outbox.push(SyncOutboxItem {
                id: "ob-idemp-create".into(),
                account_id: acc.id.clone(),
                calendar_id: cal.id.clone(),
                event_id: already_synced.id.clone(),
                remote_id: None,
                operation: OutboxOperation::Create,
                payload_json: serde_json::to_string(&already_synced).expect("json"),
                attempts: 0,
                max_attempts: 5,
                last_error: None,
                next_retry_at: None,
                created_at: "2026-12-10T10:01:00Z".into(),
                updated_at: "2026-12-10T10:01:00Z".into(),
            });
            outbox.push(SyncOutboxItem {
                id: "ob-429".into(),
                account_id: acc.id.clone(),
                calendar_id: cal.id.clone(),
                event_id: evt_429.id.clone(),
                remote_id: None,
                operation: OutboxOperation::Create,
                payload_json: serde_json::to_string(&evt_429).expect("json"),
                attempts: 0,
                max_attempts: 5,
                last_error: None,
                next_retry_at: None,
                created_at: "2026-12-10T10:02:00Z".into(),
                updated_at: "2026-12-10T10:02:00Z".into(),
            });
        }

        token_store
            .save_tokens(
                &acc.id,
                &StoredTokens {
                    access_token: "valid-token".into(),
                    refresh_token: None,
                    expires_at_utc: Some((Utc::now() + chrono::Duration::hours(1)).to_rfc3339()),
                },
            )
            .expect("tok");

        let google_mock = Arc::new(MockProvider::new(ProviderType::Google, vec![cal.clone()]));
        *google_mock.create_result.lock().expect("lock") = Some(Err(AppError::Network(
            "Google transient HTTP 429 [retry_after=180]: rate limit".into(),
        )));

        let coordinator = SyncCoordinator::with_providers(
            store.clone(),
            token_store,
            oauth,
            emitter,
            google_mock.clone(),
            Arc::new(MockProvider::new(ProviderType::Microsoft, vec![])),
        );

        let status = coordinator.sync_now(None).await.expect("sync");
        assert_eq!(status.pending_outbox_count, 1);

        let log = google_mock.log.lock().expect("lock");
        assert!(
            !log.iter().any(|entry| entry.contains("evt-idemp")),
            "already-synced Create must retire idempotently without re-pushing"
        );

        let remaining = store.list_pending_outbox(Some(&acc.id)).expect("outbox");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "ob-429");
        let retry_at = DateTime::parse_from_rfc3339(
            remaining[0].next_retry_at.as_deref().expect("retry_at"),
        )
        .expect("parse retry_at")
        .with_timezone(&Utc);
        let delta_secs = (retry_at - Utc::now()).num_seconds();
        assert!(
            delta_secs >= 170,
            "Expected Retry-After >= 180s to be respected, got {delta_secs}s"
        );
    }
}
