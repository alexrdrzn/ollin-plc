# CLAUDE.md · ollin-plc

Este repositorio contiene todo lo físico del PLC: firmware de la CPU, OllinBus del lado CPU, diseños de hardware (KiCad) y descriptores de las CPUs Oubliq.

## Alcance de este repositorio

- **Sí:** firmware Rust sobre ESP-IDF (`esp-idf-svc`) para ESP32-S3; implementación de la HAL de `ollin-runtime`; servidor `ollin-link` sobre WebSocket (W5500/WiFi) y USB-CDC; mDNS; retain; OllinBus maestro (fase de hardware); hardware en `hardware/`; descriptores en `devices/`; pruebas de riesgo en `docs/spikes/`.
- **No:** el núcleo del runtime (`ollin-runtime`), la librería del protocolo (`ollin-link`), el firmware de los módulos (`ollin-module-sdk`).

## Hardware actual de desarrollo

ESP32-S3-DevKitC-1 (variante sin confirmar) + módulo W5500 + pulsadores y LEDs. El usuario tiene osciloscopio y analizador lógico. Conexiones en la sección 2 de la Prueba A. Claude no tiene acceso físico a la placa: compila y prepara; el usuario flashea, cablea y mide.

## Especificaciones que implementa

| Especificación | Papel |
|---|---|
| [0002 Descriptores](https://github.com/alexrdrzn/ollin/blob/main/docs/specs/0002-device-descriptor.md) | Publica los descriptores de las CPUs |
| [0003 ABI](https://github.com/alexrdrzn/ollin/blob/main/docs/specs/0003-runtime-abi.md) | Host en el MCU (a través de `ollin-runtime`) |
| [0004 ollin-link](https://github.com/alexrdrzn/ollin-link/blob/main/docs/specs/0004-ollin-link.md) | Servidor |
| 0005 OllinBus *(pendiente)* | Maestro |

## Restricciones de diseño

- Núcleo 1: ciclo PLC con prioridad alta. Núcleo 0: WiFi, Ethernet, USB y comunicaciones.
- Nunca escribir en flash durante RUN (congela la caché de ambos núcleos); el retain usa otra estrategia (ver 0003 y la Prueba A).
- Pines a evitar en la DevKitC-1: GPIO0, 3, 45, 46 (*strapping*), 19 y 20 (USB), 35–37 (PSRAM octal).

## Ecosistema Ollin

Ollin es una plataforma abierta para programar PLCs: IDE, runtime, simulador, vPLC, HMI y hardware modular. Está repartida en varios repositorios:

| Repositorio | Contenido |
|---|---|
| [`ollin`](https://github.com/alexrdrzn/ollin) | **Fuente de verdad**: visión, roadmap, decisiones, matriz de compatibilidad y especificaciones compartidas |
| [`ollin-studio`](https://github.com/alexrdrzn/ollin-studio) | IDE (Tauri, escritorio y web): editores PLC (LD, FBD, SFC, ST), HMI, variadores y servos; compilador; simulador; MCP |
| [`ollin-link`](https://github.com/alexrdrzn/ollin-link) | Protocolo entre clientes (Studio, HMI, MCP) y dispositivos (PLC, vPLC, simulador): especificación y librería |
| [`ollin-runtime`](https://github.com/alexrdrzn/ollin-runtime) | Motor de ejecución WASM, ciclo de scan, forzado y watchdog; sin hardware. Incluye el vPLC |
| [`ollin-plc`](https://github.com/alexrdrzn/ollin-plc) | Firmware del PLC (ESP32-S3), OllinBus del lado CPU, hardware y descriptores de las CPUs Oubliq |
| [`ollin-module-sdk`](https://github.com/alexrdrzn/ollin-module-sdk) | SDK de módulos de expansión, OllinBus del lado módulo, firmwares de ejemplo, herramienta de conformidad |

## Reglas para trabajar en el ecosistema

1. **`ollin` es la fuente de verdad.** Antes de implementar algo que toque un contrato entre repositorios (formato de proyecto, descriptores, ABI, ollin-link, OllinBus), lee la especificación vigente en [`ollin/docs/specs`](https://github.com/alexrdrzn/ollin/tree/main/docs/specs). Si la sesión no tiene `ollin` conectado y hace falta, conéctalo en modo solo lectura en vez de suponer.
2. **Primero la especificación, después el código.** Si un cambio altera un contrato, primero se actualiza la especificación (en `ollin` o en el repositorio dueño de esa especificación) y se registra la decisión en `ollin/docs/decisions.md`.
3. **No duplicar documentación entre repositorios.** Se enlaza a la especificación; no se copia.
4. **Idioma:** documentación y especificaciones en español; código, identificadores, nombres de crates y mensajes de commit en inglés.
5. **Licencia:** MIT/Apache-2.0. No agregar dependencias GPL o AGPL.
6. **Ramas:** el trabajo va en ramas y se integra a `main` por pull request.
