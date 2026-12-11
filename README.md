# Chronos (`calendar-x86`)

Aplicación de escritorio **standalone** y **offline-first** para Windows 10/11 inspirada fielmente en la interfaz y fluidez de **Apple Calendar (macOS Sequoia/Sonoma)**, desacoplada de iCloud y diseñada para sincronizarse de forma nativa y bidireccional con **Google Calendar**, **Microsoft 365 (Outlook / Teams)** y archivos locales **`.ics` (RFC 5545)**.

---

## Características Principales

- **Multi-cuenta simultánea:** conecta múltiples cuentas de **Google** (personal, trabajo, universidad) y **Microsoft 365 / Outlook / Teams** (cuentas `@hotmail.com`/`@outlook.com` y Microsoft Entra ID corporativo/educativo) junto con calendarios locales en una sola vista unificada.
- **Arquitectura Offline-First:** toda lectura proviene de **SQLite** (modo `WAL` + búsqueda instantánea **FTS5**) y cada cambio local se registra en una cola transaccional (`sync_outbox`) para sincronizarse en segundo plano cuando hay conexión.
- **Credenciales seguras en Windows:** tokens OAuth2 (`PKCE` + servidor loopback efímero) almacenados exclusivamente en el **Administrador de Credenciales de Windows** (`keyring`), nunca en SQLite ni en archivos planos.
- **Sincronización bidireccional real:**
  - **Google Calendar API v3:** `syncToken` incremental, `etag` para detección de conflictos y mutaciones nativas de instancias recurrentes (`/instances`).
  - **Microsoft Graph API:** `deltaLink` incremental, enlaces de reuniones de **Teams** y manejo nativo de excepciones (`/instances`).
  - **Publicación multi-calendario por `ical_uid`:** guarda y actualiza un mismo evento en múltiples calendarios simultáneamente sin duplicados en pantalla.
- **Interfaz y Manipulación Directa estilo Apple Calendar:**
  - Vistas **Día**, **Semana**, **Mes** y **Año** con barra lateral colapsable, mini-calendario, tema Claro/Oscuro y vibrancia nativa de Windows (Mica/Acrylic).
  - Arrastrar para crear bloques (pasos de 15 min) con popover flotante lateral, arrastrar eventos para moverlos y redimensionar duración en Día/Semana, menú contextual (clic derecho) y portapapeles (`Ctrl+C` / `Ctrl+V`).
  - **Deshacer / Rehacer (`Ctrl+Z` / `Ctrl+Y`)** con toast de acción y **ventana de gracia de 5 segundos** antes de enviar eliminaciones a la nube.
  - **Recurrencias avanzadas (`RRULE`):** constructor visual de repeticiones y alcance granular (*Solo este evento* / *Este y los siguientes* / *Todos los eventos*).
  - **Chip de "Próxima reunión"** en la barra superior (eventos en curso o próximos en ≤ 30 min) con unión en 1 clic a Meet/Teams/Zoom.
  - **Integración nativa Windows:** ícono dinámico del día en la barra de tareas/ventana, bandeja del sistema (`System Tray` con cierre a bandeja), notificaciones nativas de múltiples recordatorios (hasta 5 por evento), instancia única e inicio automático con Windows (`--minimized`).
- **Importación y Exportación `.ics`:** soporte drag & drop y exportación de eventos o calendarios completos en formato iCalendar RFC 5545.

---

## Diagrama de Arquitectura

```mermaid
flowchart LR
    UI["Frontend React 19 + TypeScript<br/>(WebView2 / Vite / Tailwind)"]
    IPC["Tauri v2 IPC<br/>(src/services/tauriApi.ts)"]
    CMD["Comandos Tauri & Validación<br/>(src-tauri/src/commands)"]
    DB[("SQLite Local<br/>WAL + FTS5 + sync_outbox")]
    KEY[("Windows Credential Manager<br/>(keyring crate)")]
    OAUTH["OAuth2 PKCE Loopback<br/>(127.0.0.1:0, S256)"]
    SYNC["SyncCoordinator + Worker<br/>(Tokio async)"]
    GCAL["Google Calendar API v3"]
    MGRAPH["Microsoft Graph API"]

    UI <-->|"invoke / events"| IPC
    IPC <--> CMD
    CMD <--> DB
    CMD --> OAUTH
    OAUTH -->|"access/refresh tokens"| KEY
    SYNC <-->|"read/write deltas & outbox"| DB
    SYNC <-->|"load/refresh tokens"| KEY
    SYNC <-->|"HTTPS (rustls)"| GCAL
    SYNC <-->|"HTTPS (rustls)"| MGRAPH
    OAUTH <-->|"Navegador del sistema"| GCAL
    OAUTH <-->|"Navegador del sistema"| MGRAPH
```

---

## Stack Tecnológico y Seguridad

- **Desktop & Backend:** [Tauri v2](https://v2.tauri.app/) + **Rust** (edition 2021, Tokio, `rusqlite` `bundled`, `reqwest` con `rustls-tls`, `icalendar`, `rrule`, `keyring`, `window-vibrancy`, `tauri-plugin-single-instance`).
- **Frontend:** **React 19** + **TypeScript estricto** + **Tailwind CSS v3** + **Lucide Icons** + `date-fns` (`@date-fns/tz`).
- **Hardening de Producción:**
  - **CSP estricta y mínimo privilegio:** `default-src 'self'`, `script-src 'self'`, `connect-src 'self' ipc: http://ipc.localhost`, `withGlobalTauri: false` y `capabilities` mínimas sin permisos comodín.
  - **Superficie IPC validada:** validación de rutas `.ics` (anti path-traversal, bloqueo de rutas UNC y tope de 10 MiB), validación estricta de `http://`/`https://` en `open_external_url`, escape de operadores FTS5 y sanitización HTML anti-XSS en backend y frontend (cero `dangerouslySetInnerHTML`).
  - **OAuth2 PKCE & Secretos:** timeout de 180 s, verificación de `state` en tiempo constante, cierre inmediato del socket loopback, clientes HTTPS sin redirecciones automáticas (`Policy::none()`) y redacción de secretos en logs.
  - **Binario y Datos en Windows:** permisos restrictivos mediante `icacls` sobre `%APPDATA%`, instancia única (`tauri-plugin-single-instance`), compilación `release` con `lto = "thin"`, `panic = "abort"`, `overflow-checks = true` y mitigaciones MSVC (`/DYNAMICBASE`, `/NXCOMPAT`, `/HIGHENTROPYVA`, `/GUARD:CF`).

---

## Requisitos Previos en Windows

1. **Node.js** 18+ y `npm`.
2. **Rust** (`rustup`, toolchain MSVC `x86_64-pc-windows-msvc` con **Visual Studio Build Tools C++**).
3. **WebView2 Runtime** (incluido de forma nativa en Windows 10/11).

---

## Configuración OAuth y Compilación

1. **Instala las dependencias de frontend:**
   ```powershell
   npm install
   ```
2. **Configura tus credenciales OAuth2:**
   Copia la plantilla de ejemplo a `.env` en la raíz del proyecto:
   ```powershell
   Copy-Item .env.example .env
   ```
   Completa `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` (opcional en apps de escritorio) y `MICROSOFT_CLIENT_ID` siguiendo la guía detallada en [SETUP_OAUTH.md](./SETUP_OAUTH.md).
   *(Nota: `.env` está excluido en `.gitignore`; nunca subas credenciales reales al repositorio.)*

3. **Ejecuta en modo desarrollo:**
   ```powershell
   npm run tauri dev
   ```

4. **Verifica y compila el instalador de producción:**
   ```powershell
   # Validar TypeScript y bundle de Vite
   npm run build

   # Validar compilación y lint estricto en Rust
   cargo check --manifest-path src-tauri/Cargo.toml
   cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings

   # Ejecutar suite de pruebas unitarias
   cargo test --manifest-path src-tauri/Cargo.toml

   # Generar ejecutable y paquetes de instalación (.exe / .msi)
   npm run tauri build
   ```

---

## Atajos de Teclado y Gestos

| Atajo / Gesto | Acción |
| --- | --- |
| `Ctrl + N` | Nuevo evento rápido (lenguaje natural) |
| `T` | Ir a Hoy |
| `←` / `→` | Período anterior / siguiente |
| `Ctrl + 1 / 2 / 3 / 4` | Cambiar a vista Día / Semana / Mes / Año |
| `Ctrl + F` | Búsqueda instantánea local (SQLite FTS5) |
| `Ctrl + S` | Sincronizar todas las cuentas |
| `Ctrl + C` / `Ctrl + V` | Copiar y pegar evento seleccionado |
| `Ctrl + Z` / `Ctrl + Y` | Deshacer / Rehacer cambios de sesión |
| **Touchpad (Mes / Año)** | Deslizar vertical u horizontalmente para cambiar de mes / año |
| **Touchpad (Día / Semana)** | Deslizar horizontalmente para cambiar de día / semana |
