---
description: Verifica compilación completa de TypeScript, linting estricto de Rust con Clippy y ejecución de pruebas unitarias.
---

1. Ejecuta `npm run build` en la raíz del proyecto para validar tipos de TypeScript y empaquetado de Vite.
2. Ejecuta `cargo check --manifest-path src-tauri/Cargo.toml` para validar el grafo de dependencias y comandos Tauri.
3. Ejecuta `cargo clippy --manifest-path src-tauri/Cargo.toml -- -D warnings` para asegurar cero advertencias en Rust.
4. Ejecuta `cargo test --manifest-path src-tauri/Cargo.toml` para correr las pruebas de SQLite, parser `.ics` y lógica de sincronización.