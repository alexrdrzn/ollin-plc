# Ollin PLC

Hardware y firmware de los PLC Oubliq: firmware para ESP32-S3 que aloja Ollin Runtime, comunicación por Ethernet (W5500), WiFi y USB, OllinBus del lado de la CPU, diseños de hardware y descriptores de las CPUs.

- **Prueba A (runtime WASM en ESP32-S3):** [docs/spikes/spike-a-wasm-esp32s3.md](docs/spikes/spike-a-wasm-esp32s3.md)
- **Descriptor de la placa de desarrollo:** [devices/oubliq/devkit-s3.yaml](devices/oubliq/devkit-s3.yaml)

**Estado:** Fase 0. Firmware de la Prueba A listo para ejecutarse en la placa ([`spikes/spike-a/`](spikes/spike-a/)); faltan las mediciones.

Forma parte del ecosistema **Ollin**. La arquitectura, el roadmap y las especificaciones compartidas están en [`ollin`](https://github.com/alexrdrzn/ollin).

## Licencia

Doble licencia, a elección del usuario: [MIT](LICENSE-MIT) o [Apache-2.0](LICENSE-APACHE).
