# Configuración de OAuth2 para Chronos (Google Calendar & Microsoft 365)

Chronos utiliza **OAuth2 con PKCE** y un servidor loopback temporal local (`http://127.0.0.1:0` → `http://localhost:<puerto>`) directamente desde el backend en Rust. Los tokens (`access_token` y `refresh_token`) se guardan exclusivamente en el **Administrador de Credenciales de Windows** (`keyring`), nunca en SQLite ni en archivos de texto.

---

## 1. Variables de Entorno

Copia `.env.example` a `.env` en la raíz del proyecto (o define las variables en tu sistema antes de ejecutar `cargo tauri dev` o el binario compilado):

```env
GOOGLE_CLIENT_ID=tu-client-id.apps.googleusercontent.com
GOOGLE_CLIENT_SECRET=tu-client-secret-opcional
MICROSOFT_CLIENT_ID=tu-application-client-id
```

> Nota: `dotenvy::dotenv()` carga `.env` automáticamente al iniciar la aplicación en desarrollo o si el archivo `.env` se encuentra junto al ejecutable.

---

## 2. Google Calendar API (Google Cloud Console)

1. Abre [Google Cloud Console](https://console.cloud.google.com/) y crea un proyecto nuevo (por ejemplo, `Chronos Desktop`).
2. Ve a **APIs y servicios → Biblioteca**, busca **Google Calendar API** y haz clic en **Habilitar**.
3. Ve a **APIs y servicios → Pantalla de consentimiento de OAuth**:
   - Selecciona **Externo** (gratuito).
   - Completa el nombre de la aplicación (`Chronos`) y tu correo de soporte.
   - En **Permisos (Scopes)**, agrega:
     - `openid`
     - `email`
     - `profile`
     - `https://www.googleapis.com/auth/calendar`
   - En **Usuarios de prueba** (mientras esté en modo Testing), agrega tus cuentas Gmail que quieras conectar.
4. Ve a **APIs y servicios → Credenciales → Crear credenciales → ID de cliente de OAuth**:
   - **Tipo de aplicación:** **Aplicación de escritorio** (*Desktop app*).
   - Nombre: `Chronos Windows`.
   - En clientes de tipo *Desktop app*, Google permite automáticamente cualquier puerto de `http://localhost` (loopback).
5. Copia el **ID de cliente** en `GOOGLE_CLIENT_ID` y el **Secreto de cliente** en `GOOGLE_CLIENT_SECRET` dentro de `.env`.

---

## 3. Microsoft 365 / Outlook / Teams (Microsoft Entra ID / Azure Portal)

Chronos autentica contra la autoridad **`common`**:
- Authorize: `https://login.microsoftonline.com/common/oauth2/v2.0/authorize`
- Token: `https://login.microsoftonline.com/common/oauth2/v2.0/token`
- Scopes: `openid profile email offline_access User.Read Calendars.ReadWrite`

Esto permite conectar tanto **cuentas personales** (`@outlook.com`, `@hotmail.com`, `@live.com`) como **cuentas corporativas o educativas** (Microsoft 365 / Teams) simultáneamente.

### Pasos en Azure Portal (gratis, sin suscripción de pago)
1. Ingresa al [Centro de administración de Microsoft Entra](https://entra.microsoft.com/) o [Azure Portal → App registrations](https://portal.azure.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade).
2. Haz clic en **New registration** (*Nuevo registro*):
   - **Nombre:** `Chronos`
   - **Tipos de cuenta admitidos (Supported account types):** selecciona **Accounts in any organizational directory (Any Microsoft Entra ID tenant - Multitenant) and personal Microsoft accounts (e.g. Skype, Xbox)** *(esto habilita la autoridad `common`)*.
   - **Redirect URI (opcional en este paso):** selecciona la plataforma **Mobile and desktop applications** (*Aplicaciones móviles y de escritorio* — **no** Web ni SPA) y escribe:
     ```
     http://localhost
     ```
     > En aplicaciones móviles/escritorio de Microsoft Entra ID, `http://localhost` sin puerto ni ruta adicional acepta automáticamente redirecciones loopback hacia cualquier puerto dinámico (`http://localhost:<puerto>`), tanto para cuentas organizacionales como personales (`@hotmail.com`, `@outlook.com`).
3. Haz clic en **Register**.
4. En **Overview**, copia el **Application (client) ID** y colócalo en `MICROSOFT_CLIENT_ID` dentro de `.env`.
5. Ve a **Authentication → Advanced settings**:
   - Verifica que **Allow public client flows** esté configurado correctamente si tu tenant lo requiere (PKCE funciona como cliente público sin `client_secret`).
6. Ve a **API permissions → Add a permission → Microsoft Graph → Delegated permissions** y agrega:
   - `User.Read`
   - `Calendars.ReadWrite`
   - `offline_access`
   - `openid`, `profile`, `email`

---

## 4. Verificación

1. Ejecuta `cargo tauri dev`.
2. Abre **Configuración (engranaje)** en Chronos.
3. Haz clic en **Conectar Google** o **Conectar Microsoft 365**.
4. Se abrirá tu navegador del sistema únicamente para autorizar la cuenta, el servidor loopback local capturará el código PKCE, guardará los tokens en **Administrador de Credenciales de Windows** (`com.chronos.calendar`) y lanzará la sincronización inicial.
