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
- **Código:** [`spikes/spike-a/`](../../spikes/spike-a/). Ver la sección 9.

## 4. Programas de prueba

Todavía no existe el compilador, así que un **generador** ([`spike-a-gen`](../../spikes/spike-a/gen/)) produce el WAT tal como lo emitiría nuestro compilador según la ABI 0003: accesos big-endian a I, Q y M, variables locales en STATIC, temporizadores que leen `now_us` y verificación de división por cero. Cada programa existe también en **Rust nativo** equivalente, que sirve de referencia.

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

## 9. Implementación y procedimiento

### 9.1 Estructura

| Carpeta | Crate | Qué hace |
|---|---|---|
| [`spikes/spike-a/gen`](../../spikes/spike-a/gen/) | `spike-a-gen` | Genera P1–P4 como WAT big-endian (W, WF), WAT little-endian (WL) y Rust nativo equivalente (N). Generación determinista (semilla fija) |
| [`spikes/spike-a/core`](../../spikes/spike-a/core/) | `spike-a-core` | Carga un programa en una variante y lo ejecuta sobre la memoria de la ABI 0003. Lo usan tanto el verificador como el firmware |
| [`spikes/spike-a/check`](../../spikes/spike-a/check/) | `spike-a-check` | En la PC: verifica ciclo a ciclo que N = W = WF y WL = N little-endian, prueba el watchdog por *fuel* y da tiempos orientativos en x86 |
| [`spikes/spike-a/firmware`](../../spikes/spike-a/firmware/) | `spike-a-fw` | Firmware del ESP32-S3 |
| [`spikes/spike-a/tools/load.py`](../../spikes/spike-a/tools/load.py) | — | Generador de carga desde la PC para S1–S4 |

### 9.2 Preparar la PC (una sola vez)

```bash
cargo install espup ldproxy espflash --locked
```

```bash
espup install --targets esp32s3 --std
```

```bash
. ~/export-esp.sh
```

La primera compilación del firmware descarga ESP-IDF v5.5.5 y sus herramientas en `spikes/spike-a/firmware/.embuild/` (varios minutos).

### 9.3 Verificar en la PC

```bash
cd spikes/spike-a/check && cargo run --release
```

Debe terminar sin `FAIL`. Esta verificación no necesita la placa y conviene correrla después de cualquier cambio al generador.

### 9.4 Compilar y grabar

Variables de entorno opcionales al compilar:

| Variable | Uso | Valor por defecto |
|---|---|---|
| `SPIKE_WIFI_SSID`, `SPIKE_WIFI_PASS` | Red WiFi para S1 y S4 | WiFi apagado |
| `SPIKE_ETH_IP` | IP del W5500: `a.b.c.d/nn` o `dhcp` | `192.168.7.2/24` (cable directo a una PC en `192.168.7.1/24`) |

```bash
cd spikes/spike-a/firmware
```

```bash
SPIKE_WIFI_SSID="mi-red" SPIKE_WIFI_PASS="clave" cargo build --release
```

```bash
espflash flash --monitor --partition-table partitions.csv target/xtensa-esp32s3-espidf/release/spike-a-fw
```

Grabar y usar la consola por el conector **UART** de la DevKitC-1 (115200 8N1). El conector **USB** (USB-Serial-JTAG nativo) queda libre para el escenario S3. Para S3 y S4 hay que conectar ambos.

### 9.5 Uso de la consola

Al arrancar, el firmware carga P4 en N (nativo: solo reserva los 64 KB de su memoria) con período de 10 ms. Cada LED DO*k* enciende después de mantener presionado el pulsador DI*k* durante 500 ms, lo que sirve para comprobar el cableado.

| Comando | Efecto |
|---|---|
| `run [P1..P4] [N\|W\|WF\|WL]` | Carga y arranca; informa el tamaño del `.wasm`, el tiempo de carga y la memoria que consumió |
| `stop` | Detiene; salidas apagadas |
| `period <us>` | Período del ciclo (10000 por defecto; 1000 para la medición de 1 ms) |
| `wait timer\|spin` | Espera del período con interrupción de gptimer (normal) o con espera activa (sin latencia de interrupción) |
| `fuel <n>` | Presupuesto de *fuel* por ciclo en WF (el watchdog) |
| `scen S0..S5` | Etiqueta el escenario en el reporte y reinicia las estadísticas. `S5` además escribe 256 B en NVS cada 100 ms |
| `nvs off\|<ms>` | Escrituras en NVS a otro intervalo |
| `report <s>` | Intervalo del reporte (5 s por defecto) |
| `reset` | Reinicia las estadísticas acumuladas |
| `bench [ciclos]` | Corre todos los programas en todas las variantes e imprime los renglones de la primera tabla de la sección 10 (promedio y, entre corchetes, mínimo y máximo) |
| `selftest [ciclos]` | Verifica en la placa que W, WF y WL dan el mismo resultado que N |
| `extmem <bytes>` | Las reservas de memoria ≥ `bytes` van a PSRAM (16384 por defecto). `extmem 1000000` deja todo en RAM interna; `extmem 4096` libera RAM interna. Aplica a la siguiente carga |
| `status` | Configuración, memoria y red |

Formato del reporte periódico:

```text
[S4 P4/W 10000us Timer] n=500 exec=412.3/415.0/431.8us period=9998.0/10000.0/10004.0us ovr=0 | total n=12000 exec_p99=420us exec_max=440.1us dev_p99=3us dev_max=9us ovr=0 | int=180K (min 172K, block 96K) psram=8100K | nvs=0
```

- `exec`: min/avg/max de `ollin_run_task` medido con el contador de ciclos del CPU, en la ventana del reporte.
- `period`: min/avg/max del período real; `dev`: desviación absoluta respecto al nominal, con p99 y máximo acumulados desde el último `reset`, `scen` o `run`.
- `ovr`: ciclos cuyo período superó 1.5 veces el nominal.

### 9.6 Procedimiento

1. **Verificación:** `selftest` en la placa. Si falla, no seguir: el motor o el generador dan resultados distintos en Xtensa.
2. **Tiempo de ejecución (pregunta 1):** `bench 2000`. Copiar los renglones a la sección 10. Confirmar con el analizador al menos P4 en W y WF: ancho de EXEC (GPIO1) con histograma de 10 000 ciclos o más.
3. **Fuel y big-endian (pregunta 4):** columnas WF/W y WL frente a W de la misma tabla.
4. **Jitter (pregunta 2):** `run P4 W`, `period 10000` y, para cada escenario S0–S4, arrancar `load.py` con el escenario, escribir `scen Sx` y esperar al menos 10 000 ciclos (100 s a 10 ms). Medir el período en CYCLE (GPIO2) con el analizador: cada flanco es un inicio de ciclo. Anotar el último reporte. Repetir S0 y S4 con `run P1 W` y `period 1000`.
5. **Memoria (pregunta 3):** el renglón `Loaded …` de `run P4 W` da la memoria consumida al cargar; el reporte en S4 da la RAM interna libre bajo carga. Si la placa tiene PSRAM, repetir con `extmem 1000000` para medir el peor caso con todo en RAM interna.
6. **Flash (pregunta 5):** `scen S5` con P4 en W y observar EXEC y CYCLE en el analizador: duración de los huecos y si coinciden con las escrituras.

Generar la carga desde la PC (desde `spikes/spike-a/tools`):

```bash
python3 load.py s4 --wifi 192.168.1.50 --eth 192.168.7.2 --usb /dev/ttyACM0
```

### 9.7 Notas de implementación

- **Programas.** P1 tiene 1000 renglones (996 a bobinas en M más 4 que copian I0.0–I0.3 a Q0.0–Q0.3). P2 tiene 500 operaciones: ~30 % INT, ~25 % DINT, ~20 % REAL de la forma `a·k₁ + b·k₂ + k` (acotada, para no producir infinitos ni NaN) y ~25 % comparaciones. Las divisiones van protegidas como pide la ABI §6; P2 registra en promedio un diagnóstico de división entre cero por ciclo. P3 tiene 100 TON (la mitad osciladores) y 100 CTU. P4 tiene 40 TON, 40 CTU, 300 renglones y 100 operaciones intercaladas, más 4 TON de 500 ms entre DI y DO.
- **Lectura de entradas.** Los pulsadores van a GND, así que un pulsador presionado se lee como 1 en I0.*k*.
- **GPIO.** EXEC, CYCLE y las salidas se escriben directo en los registros `GPIO_OUT_W1TS/W1TC` para no sumar el costo de `gpio_set_level` a cada flanco.
- **wasmi en Xtensa.** wasmi 2.0 solo usa despacho por *tail calls* en x86, ARM, RISC-V y otras arquitecturas; en Xtensa usa el bucle portable, que es más lento. Un ESP32 RISC-V (C6, P4) sí usaría *tail calls*.
- **Afinidad del W5500.** `esp-idf-svc` crea la tarea de recepción del W5500 sin afinidad de núcleo (prioridad 15). Puede correr en el núcleo 1 mientras la tarea del ciclo (prioridad 20) espera; la tarea del ciclo la desplaza al despertar. El jitter medido incluye este efecto.
- **Watchdog.** En WF, cada ciclo recibe `fuel` unidades (10 000 000 por defecto). Al agotarse, el host pasa a STOP con las salidas en cero (ABI §5.2). P4 consume unas 18 000 unidades por ciclo.
- **Consola.** UART0 en GPIO43/44, no USB. Así el USB nativo queda libre para S3.

### 9.8 Datos preliminares (PC y QEMU)

Antes de usar la placa se corrió el verificador en x86 y el firmware en el QEMU de Espressif (ESP32-S3 sin WiFi ni W5500, que QEMU no emula). Los **tiempos** de QEMU no significan nada; la **memoria** sí, porque no depende de la temporización. Los valores que cuentan son los de la placa.

**Equivalencia.** Las cuatro variantes dan resultados idénticos durante 5000 ciclos en P1–P4 (x86).

**Tamaño de los módulos.**

| Programa | `.wasm` big-endian | `.wasm` little-endian |
|---|---|---|
| P1 | 60 KB | 60 KB |
| P2 | 55 KB | 21 KB |
| P3 | 10 KB | 10 KB |
| P4 | 40 KB | 29 KB |

**Costo big-endian en tiempo.** En x86, P2 tarda unas 2.7 veces más en W que en WL.

**Memoria (QEMU, sin PSRAM, sin WiFi ni Ethernet activos).** Con el firmware cargado quedan unos 259 KB de RAM interna libre, y el bloque contiguo mayor es de 216 KB.

| Programa y variante | RAM interna consumida al cargar |
|---|---|
| P3 W o WL | 125 KB |
| P2 WL | 144 KB |
| P4 WL | 180 KB |
| P1 W, P2 W, P4 W | No caben: falla la reserva de los 64 KB de memoria lineal |

De ahí salen tres hallazgos para D04, pendientes de confirmar en la placa:

1. **El código traducido por wasmi ocupa de 4 a 6 veces el tamaño del `.wasm`.** El motor y la tienda cuestan poco; casi todo es el código traducido más la página de memoria.
2. **La página de 64 KB pesa.** La ABI ocupa ~6 KB de esa página (cabecera, SYS, I, Q, M y STATIC de P4). La propuesta *custom page sizes* de WASM, que wasmi soporta, permitiría memorias más pequeñas; habría que evaluarla para la ABI.
3. **Sin PSRAM, wasmi no alcanza para la "máquina típica" en big-endian.** En las variantes con PSRAM (R2/R8), las reservas grandes van a PSRAM y caben; falta medir cuánto se frena el intérprete ejecutando código desde PSRAM (comando `extmem`).

También se ajustó el generador por un efecto que encontró QEMU: con todo el programa en una sola función, wasmi reserva su código traducido como un solo bloque contiguo (~96 KB en P4). Ahora el generador reparte el cuerpo en funciones de 50 instrucciones, como haría un compilador con varias POU.

**Con PSRAM (QEMU, PSRAM quad de 4 MB).** Todas las combinaciones cargan y `selftest` pasa en P1–P4 con W, WF y WL. ESP-IDF manda a PSRAM solo las reservas de 16 KB o más (la memoria lineal de 64 KB, también la de N); el código traducido, repartido en funciones pequeñas, queda en RAM interna. P1 en W consumió 207 KB internos y 64 KB de PSRAM; P4 en W, 105 KB internos y 118 KB de PSRAM. En la placa, con WiFi y Ethernet activos, P1 en W puede dejar sin RAM interna a las comunicaciones. Si pasa, `extmem 4096` manda más reservas a PSRAM (con su costo en tiempo, que también hay que medir).

**Cómo se corrió en QEMU.** Con `--cfg spike_qemu` el firmware omite el W5500 (QEMU no emula GP-SPI2) y reemplaza la autocalibración del ADC al arranque (QEMU no emula el ADC y la espera nunca termina). Esa opción nunca se usa para la placa.

```bash
RUSTFLAGS="--cfg espidf_time64 --cfg spike_qemu -C link-arg=-Wl,--wrap=adc_calc_hw_calibration_code" \
  ESP_IDF_SDKCONFIG_DEFAULTS="$PWD/sdkconfig.defaults;$PWD/sdkconfig.qemu" \
  cargo build --release --target-dir target-qemu
```

`sdkconfig.qemu` contiene `CONFIG_SPIRAM_MODE_QUAD=y` y `CONFIG_SPIRAM_MODE_OCT=n` (QEMU emula PSRAM quad, no octal). La imagen se arma con `espflash save-image --merge` y se ejecuta con `qemu-system-xtensa -machine esp32s3 -m 4M`.

**Si la placa no tiene PSRAM.** Una carga que no cabe puede abortar el firmware, porque wasmi no maneja la falta de memoria durante la traducción. La placa se reinicia y arranca en P4/N, así que la consola sigue disponible. Anotar en la sección 10 qué combinaciones no caben.

## 10. Resultados

*(Se llenan al ejecutar la prueba. La primera tabla sale del comando `bench`.)*

| Programa | N (µs) | W (µs) | WF (µs) | WL (µs) | W/N | WF/W | Memoria W (KB, interna + PSRAM) |
|---|---|---|---|---|---|---|---|
| P1 | | | | | | | |
| P2 | | | | | | | |
| P3 | | | | | | | |
| P4 | | | | | | | |

| Escenario | Período p99 (µs) | Jitter max (µs) | RAM libre int. (KB) |
|---|---|---|---|
| S0 | | | |
| S1 | | | |
| S2 | | | |
| S3 | | | |
| S4 | | | |
| S5 | | | |
