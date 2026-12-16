# Prueba A · Runtime WASM en ESP32-S3

- **Objetivo:** confirmar o descartar la decisión [D04](https://github.com/alexrdrzn/ollin/blob/main/docs/decisions.md) (programas en WASM ejecutados con wasmi en el MCU)
- **Especificación base:** [0003 ABI programa ↔ runtime](https://github.com/alexrdrzn/ollin/blob/main/docs/specs/0003-runtime-abi.md)
- **Hardware:** ESP32-S3-DevKitC-1 (cualquier variante), módulo W5500, 4 pulsadores, 4 LEDs, analizador lógico y osciloscopio

## 1. Preguntas que debe responder

1. ¿Cuánto tarda wasmi en ejecutar programas PLC representativos, comparado con Rust nativo?
2. ¿Cuánto jitter tiene el ciclo cuando WiFi, Ethernet y USB están ocupados?
3. ¿Cuánta RAM consume wasmi con un programa cargado y cuánta queda libre?
4. ¿Cuánto cuestan el *fuel metering* (watchdog) y el acceso big-endian a I, Q y M?
5. ¿Las escrituras en flash congelan el ciclo, como se espera?

## 2. Conexiones

| Señal | ESP32-S3 | Nota |
|---|---|---|
| W5500 MOSI | GPIO11 | SPI2 (FSPI) |
| W5500 MISO | GPIO13 | |
| W5500 SCLK | GPIO12 | |
| W5500 CS | GPIO10 | |
| W5500 INT | GPIO9 | |
| W5500 RST | GPIO14 | |
| W5500 3V3 / GND | 3V3 / GND | El W5500 consume ~130 mA; el regulador de la DevKit lo soporta |
| Pulsadores DI0–DI3 | GPIO4, 5, 6, 7 | A GND, con pull-up interno |
| LEDs DO0–DO3 | GPIO15, 16, 17, 18 | Con resistencia de 330 Ω a GND |
| **Medición: EXEC** | **GPIO1** | Alto durante `ollin_run_task` |
| **Medición: CYCLE** | **GPIO2** | Conmuta al inicio de cada ciclo |

Pines a **evitar**:
- GPIO0, 3, 45 y 46: pines de arranque (*strapping*).
- GPIO19 y 20: USB nativo.
- GPIO35–37: PSRAM octal, en las variantes R8.
- GPIO38 o 48: LED RGB de la placa, según la revisión.

*Antes de cablear, verificar todos los pines contra la documentación de ESP-IDF y de la placa.*

## 3. Firmware de la prueba

- **Base:** Rust + ESP-IDF (`esp-idf-svc`). WiFi, W5500 y lwIP vienen resueltos.
- **Núcleo 0:** WiFi, Ethernet, USB y un servidor TCP simple para generar carga.
- **Núcleo 1:** tarea del ciclo PLC con prioridad alta y bucle según 0003 §5 (sin ollin-link todavía).
- **Motor:** `wasmi` con el módulo embebido en el firmware (todavía no hay descarga).
- **Reporte:** cada 5 s se envían por el puerto UART las estadísticas (min/avg/max de EXEC y del período, y el *heap* libre interno y de PSRAM).

## 4. Programas de prueba

Todavía no existe el compilador, así que un **script generador** produce el WAT tal como lo emitiría nuestro compilador según la ABI 0003: accesos big-endian a I, Q y M, variables locales en STATIC, temporizadores que leen `now_us` y verificación de división por cero. Cada programa existe también en **Rust nativo** equivalente, que sirve de referencia.

| ID | Programa | Qué estresa |
|---|---|---|
| P1 | 1.000 rungs de contactos AND/OR → bobinas en M | Lógica de bits |
| P2 | 500 operaciones INT/DINT/REAL (sumas, multiplicaciones, comparaciones) sobre MW y MD | Aritmética y costo big-endian |
| P3 | 100 instancias de TON + 100 de CTU | Llamadas a FB, STATIC |
| P4 | "Máquina típica": ~500 rungs mezclando P1–P3 + DI y DO reales | Caso realista |

## 5. Variantes

| Variante | Descripción |
|---|---|
| N | Rust nativo (referencia) |
| W | wasmi, sin fuel |
| WF | wasmi con *fuel metering* |
| WL | wasmi con I, Q y M en little-endian (para aislar el costo big-endian) |
| *A* | *(Solo si W no alcanza)* WAMR, intérprete rápido y AOT |

## 6. Escenarios de carga

| ID | Carga |
|---|---|
| S0 | Sin comunicaciones |
| S1 | Ping flood + transferencia TCP sostenida por WiFi |
| S2 | Transferencia TCP sostenida por W5500 |
| S3 | Tráfico USB-CDC sostenido |
| S4 | S1 + S2 + S3 simultáneos |
| S5 | Escritura periódica en flash (NVS) durante RUN |

## 7. Medición

- **Tiempo de ejecución:** ancho del pulso en EXEC, con un histograma en el analizador de al menos 10.000 ciclos.
- **Jitter:** variación del período en CYCLE con intervalo de 10 ms (y 1 ms para P1 pequeño). Reportar min, max y p99.
- **Memoria:** *heap* libre interno y de PSRAM antes y después de cargar el módulo, y tamaño del `.wasm` frente a la memoria consumida por wasmi.
- **Tamaño del firmware:** del binario final.

## 8. Criterios de aceptación

| Criterio | Meta |
|---|---|
| P4 (máquina típica) en W/WF, escenario S0 | ≤ 1 ms por ciclo |
| Jitter del período con 10 ms, escenario S4 | ≤ ±100 µs (p99) |
| RAM interna libre con P4 cargado, S4 activo | ≥ 100 KB |
| Sobrecosto del fuel (WF frente a W) | ≤ 20 % |
| S5 | Confirmar el congelamiento y documentar la mitigación para el retain |

**Si se cumplen:** D04 pasa a **Aceptada**.
**Si no:** se prueba la variante *A* (WAMR). Si tampoco alcanza, se replantea con el backend nativo (plan C).

## 9. Resultados

*(Se llenan al ejecutar la prueba.)*

| Programa | N (µs) | W (µs) | WF (µs) | WL (µs) | W/N |
|---|---|---|---|---|---|
| P1 | | | | | |
| P2 | | | | | |
| P3 | | | | | |
| P4 | | | | | |

| Escenario | Período p99 (µs) | Jitter max (µs) | RAM libre int. (KB) |
|---|---|---|---|
| S0 | | | |
| S1 | | | |
| S2 | | | |
| S3 | | | |
| S4 | | | |
| S5 | | | |
