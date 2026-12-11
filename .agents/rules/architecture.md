---
trigger: always_on
---

# Reglas de Arquitectura y Convenciones — Chronos (Apple Calendar para Windows)

## 1. Contratos y Aislamiento de Archivos (Swarm Safety)
- `src-tauri/src/models/contracts.rs` y `src/types/contracts.ts` son la única fuente de verdad entre Rust y TypeScript. Ningún subagente puede modificar tipos compartidos sin actualizar ambos archivos y validar que compilen.
- El subagente de Frontend solo puede escribir dentro de `src/**` y `index.html`.
- El subagente de Storage/OS solo puede escribir dentro de `src-tauri/src/db/**`, `src-tauri/src/os/**`, `src-tauri/src/ics/**` y `src-tauri/migrations/**`.
- El subagente de Sync/OAuth solo puede escribir dentro de `src-tauri/src/providers/**` y `src-tauri/src/sync/**`.

## 2. Estándares de Backend en Rust (Tauri v2)
- Prohibido usar `.unwrap()` o `.expect()` en código de producción dentro de `src-tauri/src/`. Usa `thiserror` para errores de dominio y propaga `Result<T, String>` (o un tipo `AppError` serializable con `serde::Serialize`) hacia los comandos Tauri.
- SQLite debe usar `rusqlite` con la feature `bundled` habilitada en `Cargo.toml` para evitar dependencias de DLLs externas en Windows, inicializado en modo `WAL` (`PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;`).
- Todas las fechas y horas en SQLite y en tránsito IPC deben almacenarse en formato ISO-8601 UTC (`DateTime<Utc>` de `chrono`), dejando la conversión a zona horaria local y el cálculo de recurrencias para la capa de presentación o expansión controlada.
- Los tokens OAuth (`access_token`, `refresh_token`) nunca deben guardarse en SQLite, logs ni archivos planos; deben persistirse exclusivamente mediante el crate `keyring` en el Administrador de Credenciales de Windows.

## 3. Estándares de Frontend (React + TypeScript + Estética Apple)
- TypeScript estricto sin `any`. Toda comunicación con Rust pasa exclusivamente por `src/services/tauriApi.ts`.
- Respetar el lenguaje visual de Apple Calendar (macOS Sequoia/Sonoma): diseño limpio, controles de ventana personalizados integrados en la barra superior, bordes sutiles de 1px, soporte automático para modo claro y oscuro, y edición mediante popovers flotantes sin modales invasivos.
- Prohibido abrir ventanas externas de navegador o dependencias que requieran Electron; toda la UI corre dentro del WebView2 de Tauri.
