# Prueba A · código

Código de la [Prueba A (runtime WASM en ESP32-S3)](../../docs/spikes/spike-a-wasm-esp32s3.md). La estructura, la forma de compilar y el procedimiento están en la sección 9 de ese documento.

| Carpeta | Contenido |
|---|---|
| `gen/` | Generador de los programas P1–P4 (WAT y Rust nativo) |
| `core/` | Carga y ejecución de un programa en las variantes N, W, WF y WL |
| `check/` | Verificación en la PC (`cargo run --release`) |
| `firmware/` | Firmware del ESP32-S3 |
| `tools/load.py` | Carga de comunicaciones desde la PC (S1–S4) |
