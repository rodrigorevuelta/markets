# Markets

Aplicación de escritorio nativa en Rust que descarga cotizaciones históricas de
[Alpaca](https://alpaca.markets) y las muestra como **gráfico interactivo de velas
japonesas con volumen**. La interfaz está hecha con [`egui`/`eframe`](https://github.com/emilk/egui)
y la gráfica con [`egui_plot`](https://github.com/emilk/egui_plot).

![Rust](https://img.shields.io/badge/Rust-2024-000?logo=rust) ![Plataforma](https://img.shields.io/badge/Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-escritorio-4c9aff)

## Características

- **Velas japonesas** (OHLC) con mechas y cuerpos, y **volumen** debajo; todos los
  paneles comparten el eje X (zoom y desplazamiento sincronizados).
- **Interacción completa**: arrastrar para desplazar, rueda para hacer zoom, clic
  derecho y arrastrar para seleccionar una zona, doble clic para restablecer.
- **Tooltips** con apertura, máximo, mínimo, cierre, volumen, operaciones y VWAP de
  la vela bajo el cursor, además del valor de cada indicador activo.
- **Indicadores técnicos** (menú *Indicadores*):
  - Medias sobre el precio: **SMA 20**, **SMA 50**, **SMA 200**, **EMA 20** y **EMA 50**.
  - **Bandas de Bollinger** (20, 2) y **VWAP** acumulado.
  - **Volumen medio** (SMA 20) superpuesto a las barras de volumen.
  - Panel **RSI (14)** de Wilder con guías en 30 y 70.
  - Panel **MACD (12, 26, 9)** con línea MACD, señal e histograma.
  - Panel **Estocástico (14, 3, 3)** con guías en 20 y 80.
  - Panel **ATR (14)** de Wilder.
  - **Escala logarítmica** de precios.
- **Leyenda con colores**: encima de cada gráfica se muestra el color, el nombre
  y el último valor de cada indicador activo, además de las velas alcistas y
  bajistas y las guías discontinuas.
- **Pestaña «Cartera» (multidivisa + IRPF España)**: registra tus compras de
  **acciones/ETF** o **posiciones en divisas** indicando fecha de adquisición y
  moneda de pago. Calcula el capital invertido, el valor bruto actual, el
  **efecto divisa** (aplicando automáticamente los tipos de cambio históricos en
  la fecha de compra frente al tipo de cambio actual del BCE, o un tipo manual),
  permite visualizar toda la cartera en **cualquier divisa** (`EUR`, `USD`, `GBP`,
  `CHF`, `JPY`, etc.) y obtiene el **valor neto descontando el IRPF del ahorro en
  España** (19 %, 21 %, 23 %, 27 % y 30 %, con compensación de ganancias y
  pérdidas, vista FIFO o agrupada y exportación a CSV).
- **Pestaña «Divisas»**: comparador interactivo de todas las divisas mundiales
  publicadas por el BCE (sin necesidad de clave API adicional), con gráfica
  multidivisa en variación porcentual, índice base 100 o tipo nominal, conversor
  instantáneo de importes, tabla comparativa completa, matriz de tipos cruzados
  todas contra todas y exportación a CSV.
- **Pestaña «Horarios»**: reloj de Madrid en directo y apertura, cierre y estado
  actual de 41 mercados de todo el mundo (Europa, América, Asia-Pacífico y
  África/Oriente Medio) convertidos automáticamente a hora de Madrid, con horario
  de verano, pausas de mediodía, sesiones que cruzan medianoche (como Auckland),
  cuenta atrás hasta el próximo cambio y referencia de la hora local de cada bolsa.
- **Pestaña «Indicadores»**: guía integrada que explica cada indicador (qué es,
  cómo se calcula, cómo interpretarlo y advertencias) usando los mismos colores
  que la gráfica.
- **Tema oscuro y claro**: botón *Tema* en la barra superior para alternar entre
  ambos; la elección se guarda entre sesiones y se aplica a toda la interfaz, la
  gráfica y la guía.
- **Buscador de símbolos** con autocompletado (por ticker o nombre de empresa):
  escribe en el campo *Símbolo* y elige una sugerencia.
- **Watchlist** lateral: añade el símbolo actual, quita entradas o pulsa una para
  cargarla.
- **Exportación**: velas a **CSV** (UTF-8 con BOM, fecha ISO 8601 UTC, punto decimal)
  o captura de la ventana a **PNG** desde el menú *Exportar*.
- **Streaming en vivo** por WebSocket (*En vivo*): las operaciones actualizan la
  última vela en tiempo real (cierre, máximo, mínimo y volumen), con reconexión
  automática e indicador de estado.
- **Resumen del periodo**: último cierre, variación absoluta y porcentual, máximo,
  mínimo, volumen total y número de velas.
- **Caché SQLite incremental**: las velas consultadas se guardan en una base de
  datos local (`cache.db`). Al volver a pedir un símbolo o cambiar el rango se
  muestra al instante lo ya descargado y **solo se piden a Alpaca los huecos que
  faltan** (velas nuevas o un rango más antiguo); si la caché está fresca, no se
  hace ninguna petición.
- **Robustez**: reintentos automáticos ante límites de peticiones (429), errores
  5xx y fallos de red; preferencias persistentes entre ejecuciones (símbolo,
  temporalidad, rango, feed, watchlist, indicadores, tema, opciones de Auto/En vivo).
- **Auto (30 s)**: refresco incremental que pide solo las velas nuevas y las fusiona
  con las existentes sin perder el zoom.
- Descarga en segundo plano: la interfaz nunca se bloquea mientras se consulta la API.
- Mensajes de error claros (credenciales, feed, símbolo, límite de peticiones, red) con
  botón **Reintentar**, y formato de números y fechas en español.

## Requisitos

- **Rust** estable reciente (probado con 1.92). El proyecto usa *edition 2024*.
- Una cuenta de Alpaca con claves de API. Puedes crearlas en
  <https://app.alpaca.markets> → **API Keys** (sirven tanto las de *Paper Trading*
  como las de *Live*).
- Conexión a internet.

> En el plan gratuito los datos pueden llegar con ~15 minutos de retraso y el feed
> disponible suele ser **IEX** (o **SIP** retrasado). Con una suscripción de pago
> se accede a datos consolidados en tiempo real. El streaming en vivo con feed
> **Auto** usa siempre **IEX**, disponible en el plan gratuito.

## Configuración

1. Copia la plantilla y renómbrala a `.env`:

   ```powershell
   Copy-Item .env.example .env
   ```

   En macOS/Linux:

   ```bash
   cp .env.example .env
   ```

2. Rellena tus claves en `.env`:

   ```ini
   ALPACA_API_KEY_ID=tu_key_id
   ALPACA_API_SECRET_KEY=tu_secret_key
   ```

   También se aceptan los nombres `APCA_API_KEY_ID` y `APCA_API_SECRET_KEY` que usa
   el SDK oficial de Alpaca.

3. Ejecuta la aplicación **desde la carpeta del proyecto** (donde están `Cargo.toml`
   y `.env`).

Las claves nunca se escriben en el código ni se suben al repositorio: `.env` está
incluido en `.gitignore`.

### Variables de entorno

| Variable | Obligatoria | Valor por defecto | Descripción |
|---|---|---|---|
| `ALPACA_API_KEY_ID` (o `APCA_API_KEY_ID`) | Sí | — | Key ID de la API de Alpaca. |
| `ALPACA_API_SECRET_KEY` (o `APCA_API_SECRET_KEY`) | Sí | — | Secret key de la API de Alpaca. |
| `ALPACA_FEED` | No | `auto` | `auto`, `iex` o `sip`. |
| `ALPACA_ADJUSTMENT` | No | `split` | `raw`, `split`, `dividend` o `all`. |
| `ALPACA_DATA_BASE_URL` | No | `https://data.alpaca.markets` | URL base de la API de datos (velas). |
| `ALPACA_TRADING_BASE_URL` | No | `https://paper-api.alpaca.markets` | URL base de la API de negociación (lista de activos del buscador). |
| `ALPACA_STREAM_URL` | No | `wss://stream.data.alpaca.markets/v2` | WebSocket de datos en vivo; se le añade `/iex` o `/sip`. |
| `MARKETS_CACHE_DIR` | No | carpeta de datos locales del usuario | Carpeta donde se guarda la caché de velas y activos. |

## Ejecución

```powershell
cargo run --release
```

La primera compilación descarga y compila las dependencias (puede tardar varios
minutos). Para desarrollo, `cargo run` también funciona: el perfil `dev` compila las
dependencias con optimizaciones para que la interfaz vaya fluida.

### Uso

1. Escribe un ticker en **Símbolo** (por ejemplo `AAPL`, `MSFT`, `TSLA` o `BRK.B`).
   Mientras escribes verás sugerencias de Alpaca; elige una o pulsa **Cargar**/Intro.
2. Ajusta **Temporalidad** y **Rango**; pulsa **Cargar** para aplicar los cambios.
3. Mueve el ratón sobre la gráfica para ver el detalle de cada vela.
4. Arrastra para desplazarte, usa la rueda para el zoom y haz doble clic para
   restablecer la vista.
5. Activa **Auto (30 s)** para refrescar solo las velas nuevas, o **En vivo** para
   actualizar la última vela con las operaciones del mercado.
6. Abre el menú **Indicadores** para activar medias, volumen medio, RSI, MACD o la
   escala logarítmica. El menú **Exportar** guarda un CSV o un PNG.
7. La **watchlist** (panel izquierdo) guarda tus símbolos; pulsa uno para cargarlo.
   Puedes ocultarla con el botón *Watchlist* de la barra superior.
8. Pulsa **Tema: Oscuro/Claro** para cambiar entre el tema oscuro y el claro.

## Estructura del proyecto

```
src/
├── main.rs       Punto de entrada: carga .env y abre la ventana (eframe).
├── config.rs     Lectura y validación de variables de entorno.
├── alpaca.rs     Cliente HTTP de velas y activos, paginación, reintentos y errores.
├── model.rs      Tipos de dominio (velas, activos, temporalidad, rango, feed, resumen).
├── format.rs     Formato de números y fechas en español.
├── fx.rs         Pestaña «Divisas»: tipos de cambio del BCE, tipos cruzados y comparador.
├── guide.rs      Pestaña de ayuda que explica cada indicador.
├── indicators.rs Cálculo de SMA, EMA, Bollinger, VWAP, RSI, MACD, estocástico y ATR.
├── portfolio.rs  Pestaña «Cartera»: valoración multidivisa, efecto divisa e IRPF España.
├── storage.rs    Preferencias persistentes, base de datos de cartera y caché SQLite.
├── theme.rs      Paletas de los temas oscuro y claro y estilos de egui.
├── chart.rs      Dibujo de velas, volumen, indicadores y paneles con egui_plot.
├── stream.rs     Streaming en vivo por WebSocket (autenticación, trades, reconexión).
├── export.rs     Exportación a CSV y PNG.
└── app.rs        Interfaz, estado, búsqueda, watchlist y descargas en segundo plano.
```

### Detalles de implementación

- Se consulta `GET /v2/stocks/{symbol}/bars` con los parámetros `timeframe`,
  `start`, `limit`, `adjustment`, `sort` y, opcionalmente, `feed`.
- La respuesta se pagina siguiendo `next_page_token` (hasta 60 páginas) para cubrir
  rangos largos con temporalidades pequeñas.
- No se envía `end`: Alpaca devuelve el dato más reciente permitido por la
  suscripción.
- Cada descarga se ejecuta en un hilo aparte y se comunica con la interfaz mediante
  un canal; un identificador de petición descarta respuestas obsoletas si se lanzan
  varias consultas seguidas.
- Las velas diarias/semanales usan la fecha de sesión en UTC; las intradía se
  muestran en la hora local del equipo.
- **Reintentos**: hasta 3 intentos con espera exponencial (400 ms, 800 ms…) ante
  HTTP 429, 500, 502, 503, 504 y errores de red; si el servidor envía `Retry-After`
  se respeta (con un tope de 10 s). Los errores definitivos (401, 403, 422…) no se
  reintentan.
- **Caché SQLite**: base de datos `cache.db` en `%LOCALAPPDATA%\markets\cache`
  (Windows; `$XDG_CACHE_HOME/markets` o `~/.cache/markets` en el resto),
  usando `rusqlite` con SQLite embebido (`bundled`). Las velas se agrupan por
  serie `(símbolo, temporalidad, feed, ajuste)`, independientes del rango, con
  clave primaria por instante UTC: las velas repetidas se actualizan (*upsert*) y
  nunca se duplican. La tabla `series_meta` guarda el inicio de cobertura, la
  última vela y la última revalidación de cada serie.
- **Solo datos nuevos**: al cargar un rango, si la caché ya lo cubre y está fresca
  (TTL según la temporalidad: 30 s en 1 min, 2 min en 5 min, 15 min en 1 h,
  30 min en 1 día, 2 h en 1 semana…) no se hace ninguna petición. Si pasó el TTL
  se pide solo desde la última vela guardada hasta ahora (actualizando la vela en
  curso); si el rango pedido empieza antes de la cobertura, se pide solo ese hueco
  anterior con el parámetro `end`. El botón **Actualizar** fuerza esa comprobación
  incremental y **Auto (30 s)** sigue pidiendo solo las velas nuevas. La lista de
  activos se guarda 24 h en la misma base de datos.
- **Preferencias**: se guardan con el almacenamiento de `eframe` (junto a la
  geometría de la ventana) y se restauran al arrancar; la última vista se carga
  automáticamente.
- **Auto**: pide desde `última vela − duración del timeframe`, fusiona por instante
  de inicio (las velas nuevas reemplazan a las antiguas) y actualiza la caché
  SQLite.
- **Streaming**: WebSocket `wss://stream.data.alpaca.markets/v2/{iex|sip}`; tras
  autenticarse se suscribe a `trades` del símbolo. Cada operación actualiza la última
  vela o abre una nueva si cambia de periodo. Si la conexión se cae se reintenta cada
  3 s; un rechazo de credenciales/feed se muestra como error sin reintentar.
- **Exportar PNG**: se pide una captura a la ventana (`ViewportCommand::Screenshot`,
  soportado por el renderizador wgpu) y se codifica como PNG; incluye toda la ventana
  (controles, watchlist y gráfica).
- **Buscador**: `GET /v2/assets?status=active&asset_class=us_equity` en la API de
  negociación. Si falla (por ejemplo, claves solo de datos), el campo sigue
  aceptando cualquier ticker escrito a mano.

## Solución de problemas

| Síntoma | Causa probable y solución |
|---|---|
| «No se encontraron las credenciales de Alpaca…» | Falta `.env` o está vacío. Créalo a partir de `.env.example` y ejecuta la app desde la carpeta del proyecto. No pongas comillas alrededor de los valores. |
| HTTP 401 | El key ID o el secret no son correctos (o pertenecen a otra cuenta). Vuelve a copiarlos desde el panel de Alpaca. |
| HTTP 403 | Tu suscripción no incluye el feed elegido. Prueba **Auto** o **IEX** (también en el streaming). |
| «Sin datos para esta consulta» | El símbolo no cotiza, el mercado está cerrado y no hay velas en ese rango, o el rango es demasiado corto para la temporalidad. Prueba `5D`, `1M` o `1A`. |
| HTTP 429 | Se reintenta automáticamente hasta 3 veces respetando `Retry-After`. Si persiste, espera unos segundos y pulsa **Reintentar** o **Actualizar**. |
| Error de conexión | Comprueba tu conexión y, si usas un proxy, la configuración del sistema. |
| Las sugerencias de símbolos no aparecen | La lista de activos se descarga de `paper-api.alpaca.markets`; si tus claves son solo de datos o la red lo bloquea, escribe el ticker y pulsa **Cargar** igualmente. |
| «En vivo sin conexión» | Revisa que tu plan incluya el feed seleccionado: con **Auto** o **IEX** funciona en el plan gratuito; **SIP** requiere suscripción. |
| La ventana entera parpadea al mover el ratón por encima | En Windows 11 24H2/25H2, la ruta rápida de composición de DWM (MPO / *independent flip*) parpadea con algunas GPU (p. ej. Intel Arc) cuando una ventana sin bordes ocupa todo el monitor. La app mantiene una ventanita auxiliar translúcida de 4×4 px que fuerza la composición normal y lo evita (`src/overlay.rs`). |
| La ventana no se abre o se ve mal | Actualiza los controladores gráficos. La app usa el renderizador por defecto de `eframe` (wgpu). |

## Aviso

Los datos se muestran únicamente con fines informativos y no constituyen
asesoramiento financiero. El uso de la API está sujeto a los términos de Alpaca.

## Licencia

MIT.
