# Buscador de Archivos en Rust (Alternativa Ligera a Everything)

*   **Author:** Noukah
*   **Status:** Implemented (v1 — Pivoted to Win32 + Direct2D + DirectWrite after Phase 0 Spike)
*   **Date:** 2026-12-16

> **Nota de Fase 0 (Resultados empíricos en equipo objetivo):** el *spike* de `eframe` + `glow` (OpenGL 2+) consumió **65.42 MB** de *Private Working Set* (ventana vacía, 4.02 MB binario), incumpliendo el *checkpoint* de `≤ 30 MB`. El *spike* de **Win32 + Direct2D + DirectWrite** consumió **9.14 MB** abierto (**1.26 MB** tras `EmptyWorkingSet`, binario de **163 KB**), por lo que el autor aprobó el pivote a **Win32 + Direct2D + DirectWrite** para la implementación de `everything-ui`.

--------------------------------------------------------------------------------

## Overview

Este documento diseña un buscador local de archivos para Windows (`x86_64`) en **Rust** como alternativa ligera a **Voidtools Everything**, con el objetivo de reducir el consumo de memoria privada a **≤ 50 MB** (frente a la línea base estimada de ~100–200 MB observada en Everything con índices de orden rápido activos) y lograr un arranque posterior de la interfaz en **< 500 ms**.

La aplicación opera en modo **híbrido** mediante un **único viewport raíz** con un sistema de temas unificado (basado en el prototipo de Figma `Everything-en-rust`) y detección automática del idioma del sistema (`es` / `en`):

1.  **Ventana completa (`Ventana search`):** interfaz sin barra de título nativa de Windows (`1102 × 690`), con barra de menús (`Archivo`, `Ver`, `Filtros`, `Opciones`), botón de tres puntos (`...`) para Configuración y Temas, controles de ventana personalizados, barra de búsqueda principal, tabla virtualizada (`Nombre`, `Ubicación`, `Fecha de modificación`) y barra de estado inferior (`Info bar`).
2.  **Barra de búsqueda flotante (`Barra de búsqueda`):** invocada desde cualquier aplicación mediante un **atajo global configurable** (`Alt+Space` por defecto). Inicia en estado compacto (`613 × 46`, `Estado=Compacta`) y se expande al escribir (`613 × 465`, `Estado=Expandida`).

## The Problem

En Windows, el Explorador de archivos presenta latencias altas al buscar en discos completos. Voidtools Everything reduce esa latencia de consulta, pero en el flujo diario del autor presenta tres problemas:

1.  **Alto consumo de RAM en reposo (~100–200 MB estimados):** mantener en memoria el índice completo junto con arreglos adicionales de ordenamiento rápido (*fast-sort*) para tamaño y fecha eleva la memoria residente mientras el programa permanece abierto.
2.  **Espera al abrir o reindexar:** reconstruir el índice desde la MFT o cargar una base de datos grande introduce una pausa antes de poder consultar archivos, dependiente del número de entradas y del almacenamiento.
3.  **Falta de personalización visual y barra flotante integrada:** carece de tokens de color unificados y de una barra flotante compacta que comparta el mismo estilo visual que la ventana principal.

La solución separa privilegios en dos procesos: un **servicio de Windows (`everything-service`)** que lee la **NTFS `$MFT`**, mantiene un índice compacto por volumen en disco mapeado con **`mmap` (`memmap2`)** en formato *Structure of Arrays* (SoA), lo sincroniza con el **USN Journal** y ejecuta las consultas en paralelo; y una **interfaz sin privilegios (`everything-ui`)** en **`egui` + `eframe` sobre OpenGL 2+ (`glow`)** que recibe únicamente las filas visibles paginadas por un **Named Pipe**.

## Goals

*   **Consumo de memoria privada combinado ≤ 50 MB:** mantener el *Private Working Set* combinado (`everything-service` + `everything-ui`) en **≤ 50 MB** con la ventana abierta y **≤ 35 MB** en reposo en la bandeja del sistema sobre un conjunto de **1 000 000–2 000 000** de archivos. *(El `Total Working Set` que incluye páginas `mmap` administradas por Windows se documenta y mide por separado; ver Sección 5).*
*   **Arranque posterior < 500 ms:** al reabrir `everything-ui` con el servicio activo (o tras reiniciar `everything-service` con mapa MFT persistido y hasta 500 cambios USN pendientes), disponer de resultados en **< 500 ms** sin reescanear la MFT completa.
*   **Latencia de consulta < 50 ms:** filtrar y actualizar las filas visibles en **< 50 ms** por pulsación de tecla sobre 1 000 000 de entradas.
*   **Detección automática de idioma (`es` / `en`):** detectar el idioma de Windows al iniciar (coincidencia de prefijo BCP-47; respaldo `en` y selección manual en Configuración) usando tablas `&'static str` (`< 20 KB` en sección de solo lectura).
*   **Interfaz híbrida unificada y personalizable:**
    *   Homogeneizar la paleta visual entre `Ventana search` y `Barra de búsqueda` mediante `ThemeTokens` configurables desde `...` (presets `DarkUnified` y `BlueFigmaUnified`).
    *   Incluir barra de menús (`Archivo`, `Ver`, `Filtros`, `Opciones`) y menú `...` para Configuración y Temas.
    *   Pre-rasterizar en tiempo de compilación los 5 iconos vectoriales SVG activos de `icons everything/` (normalizados a blanco con alfa para tintado por tema).
*   **Navegación por teclado y acciones sobre resultados (en ambas vistas):**
    *   Navegación con teclas de dirección (`↑` / `↓`) entre los resultados.
    *   **Doble clic o `Enter`:** abre el archivo seleccionado con la aplicación predeterminada del sistema bajo el usuario estándar.
    *   **Clic derecho:** despliega el menú contextual nativo de Windows (`IContextMenu`) para el archivo o carpeta seleccionado.
*   **Flujo de foco y cierre en la barra flotante:**
    *   Atajo global configurable (`Alt+Space` por defecto). Si la barra ya está visible y enfocada, el atajo la oculta; si está visible en segundo plano sin foco, le devuelve el foco.
    *   Botón `X` visible solo cuando hay texto en la barra; su función es limpiar el texto y colapsar a `Estado=Compacta` sin ocultar la barra.
    *   **Barra vacía:** presionar `Esc` o hacer clic fuera de la ventana la oculta en reposo en la bandeja del sistema.
    *   **Barra con texto:** presionar `Esc` la oculta en la bandeja y limpia el texto; hacer clic fuera de la ventana la mantiene visible con su texto, pero cede el foco y la prioridad de orden Z al elemento presionado.
    *   **Tras abrir un resultado (`Enter` o doble clic):** si el lanzamiento tiene éxito, la barra se oculta en la bandeja y limpia el texto; si falla, permanece abierta mostrando el mensaje de error.

## Non-Goals

Quedan fuera del alcance de esta primera versión (v1):

*   **Servidores de red integrados:** sin servidor HTTP, ETP (*Everything Transfer Protocol*) ni FTP.
*   **Indexación de contenido de archivos:** no se leerá ni indexará el texto interno de documentos (PDF, DOCX, código).
*   **Indexación de metadatos extendidos ni orden rápido global:** sin propiedades EXIF, duración multimedia, etiquetas ID3 ni arreglos *fast-sort* en RAM para ordenar todo el disco por fecha o tamaño.
*   **API IPC / SDK externo:** sin interfaz pública para plugins o lanzadores de terceros.
*   **Soporte multiplataforma y ARM64:** v1 apunta exclusivamente a Windows `x86_64`.
*   **Volúmenes no NTFS, extraíbles (USB *hot-plug*) y red (SMB):** v1 indexa únicamente volúmenes NTFS fijos locales (`DRIVE_FIXED`).
*   **Iconos por tipo de archivo y fuentes CJK/no latinas:** v1 usa texto (sin `SHGetFileInfoW`) e incrusta `Figtree` (latino) sin paquetes de fuentes CJK (15–25 MB cada uno).

## Open Questions

Ninguna pregunta abierta bloquea v1. Las decisiones previas (comportamiento de la barra tras abrir un archivo y prerrequisito del entorno Rust) quedaron cerradas en `Goals` y en el apartado de `Prerrequisitos de Entorno`.

## Critical User Journeys (CUJs)

### CUJ 1: Instalación única, primer arranque e indexación inicial

*   **Given:** El usuario ejecutó `everything-service install` con elevación UAC (registrando `SERVICE_AUTO_START` y el directorio de datos accesible solo para `LocalSystem` y `Administrators`) y abre `everything-ui.exe` como usuario estándar.
*   **When:** La aplicación se conecta al Named Pipe del servicio durante el primer escaneo NTFS.
*   **Then:** Se abre `Ventana search` en el idioma detectado (`es` o `en`), `Info bar` muestra progreso y porcentaje de escaneo de cada volumen NTFS fijo, el servicio genera `index_{volume_guid}.bin` y `mft_map_{volume_guid}.bin`, y al finalizar el *Private Working Set* combinado queda en **≤ 50 MB**.

### CUJ 2: Arranque posterior con sincronización incremental

*   **Given:** Existen archivos de índice persistidos de una sesión anterior y el sistema de archivos NTFS registró cambios (p. ej. 500 eventos) mientras la UI o el servicio estuvieron detenidos.
*   **When:** El usuario abre `everything-ui` (o el servicio reinicia con `usn_journal_id` intacto).
*   **Then:** Si el servicio ya estaba activo, la UI se conecta y queda lista en < 500 ms. Si el servicio reinició, mapea el índice guardado, carga el mapa MFT y aplica solo los deltas pendientes del USN Journal sin reescanear la MFT completa (si el diario fue reiniciado o desbordado, reescanea la MFT en segundo plano).

### CUJ 3: Búsqueda en ventana completa, navegación y personalización

*   **Given:** `Ventana search` está abierta y conectada al servicio.
*   **When:** El usuario escribe una consulta en `Search bar`, navega con `↑` / `↓`, abre un archivo con `Enter` o doble clic, abre el menú contextual nativo con clic derecho, o abre `...` para cambiar tema, idioma o atajo global.
*   **Then:** La tabla virtualizada (`view list documents`) solicita y actualiza las filas visibles en < 50 ms; `Enter`/doble clic ejecuta el archivo bajo usuario estándar, clic derecho muestra el menú nativo de Windows, y el cambio de tema actualiza de forma unificada ambas vistas y se guarda en `config.toml`.

### CUJ 4A: Barra flotante — apertura, búsqueda y limpieza

*   **Given:** `everything-ui` está en reposo en la bandeja del sistema (iniciada manualmente o mediante `start_with_windows`) con el atajo global configurado (`Alt+Space` por defecto).
*   **When:** El usuario pulsa el atajo, escribe una consulta, navega con `↑` / `↓` y luego hace clic en `X`.
*   **Then:** Al pulsar el atajo aparece `Barra de búsqueda` en `Estado=Compacta` (sin `X`, campo enfocado). Al escribir aparece `X` y la tarjeta se expande a `Estado=Expandida` (`240 ms`) mostrando resultados. Al pulsar `X` se limpia el texto, la tarjeta colapsa a `Estado=Compacta` (`200 ms`) y la barra permanece visible y enfocada.

### CUJ 4B: Barra flotante — reglas de foco, cierre y lanzamiento

*   **Given:** `Barra de búsqueda` está visible.
*   **When:** El usuario presiona `Esc`, hace clic fuera de la ventana, pulsa el atajo global o abre un resultado (`Enter`/doble clic).
*   **Then:**
    *   Barra vacía + (`Esc` o clic fuera) → se oculta en la bandeja.
    *   Barra con texto + `Esc` → se oculta en la bandeja y limpia el texto.
    *   Barra con texto + clic fuera → permanece visible con su texto y cede foco y orden Z al elemento presionado.
    *   `Enter` o doble clic sobre un resultado → si abre correctamente, se oculta en la bandeja y limpia el texto; si falla, muestra aviso en la barra.
    *   Atajo global mientras está visible → si tiene foco, se oculta; si no tiene foco, recupera el foco.

--------------------------------------------------------------------------------

## Technical Plan (Architecture)

### 1. Topología de Procesos y Comunicación

El workspace Cargo produce dos ejecutables y una biblioteca compartida (`everything-core`), manteniendo la propiedad del índice y las búsquedas **dentro de `everything-service`** para evitar bloqueos de `mmap` entre procesos, `UsnOverlay` duplicado y exposición directa del índice en disco:

```text
+-------------------------------------------------------------------+
|  everything-service (Servicio de Windows / LocalSystem)           |
|  - Lector NTFS $MFT en dos pasadas (FSCTL_ENUM_USN_DATA)          |
|  - Monitor USN Journal (FSCTL_READ_USN_JOURNAL, OVERLAPPED)       |
|  - Almacén por volumen: index_{guid}.bin (mmap SoA) + deltas USN  |
|  - Motor de consultas paralelo (memchr2 + std::thread::scope)     |
|  - Servidor Named Pipe: \\.\pipe\rust_everything_ipc (OVERLAPPED) |
+------------------------------+------------------------------------+
                               |  bincode 1.3 (u32 LE + máx. 1 MiB)
                               |  Query / Status / Rescan
                               |  QueryResult / ScanProgress / IndexChanged
                               v
+-------------------------------------------------------------------+
|  everything-ui (Usuario Estándar - Sin UAC - Instancia Única)     |
|  - Cliente Named Pipe (hilo con retroceso exponencial)            |
|  - Caché LRU asíncrona de Fecha de modificación (4 096 entradas)  |
|  - UI egui + eframe sobre OpenGL 2+ (glow, sin wgpu)              |
|      ├── Viewport raíz único: Hidden | MainWindow | FloatingBar   |
|      ├── Bandeja del sistema (tray-icon) + Atajo (global-hotkey)  |
|      └── Win32 Shell: ShellExecuteW + IContextMenu/2/3 (WNDPROC)  |
+-------------------------------------------------------------------+
```

### 2. Formato Binario por Volumen (`index_{volume_guid}.bin`) y Memoria SoA

Los archivos residen en `%ProgramData%\RustEverything\` con acceso exclusivo para `LocalSystem` y `Administrators`. Se genera **un archivo por cada volumen NTFS fijo** (`DRIVE_FIXED`), permitiendo compactación y recuperación independientes:

*   **Cabecera (`IndexHeader`, 104 bytes fijos, *little-endian*, `#[repr(C)]`):** alineada a 8 bytes sin relleno oculto: `magic: [u8; 8]` (`b"RUSTEV01"`), `version: u32` (`1`), `flags: u32`, `volume_guid: [u8; 16]`, `usn_journal_id: u64`, `last_usn: i64`, `entry_count: u32`, `root_entry_idx: u32`, `drive_letter: u8`, `_pad: [u8; 7]`, `entries_offset: u64` (`104`), `names_offset: u64` (alineado a 8 bytes tras la tabla de nodos), `names_len: u64`, `block_index_offset: u64` (alineado a 4 bytes tras `names_blob`), `block_count: u32`, `checksum_crc32: u32` (CRC32 sobre los bytes `0..100` concatenados con `104..EOF`).
*   **Tabla fría de nodos (`Entry`, `#[repr(C)]`, 12 bytes fijos, alineación 4):** `parent_idx: u32` (`u32::MAX` para raíz), `name_offset: u32`, `name_len: u16`, `flags: u16` (bit 0 = directorio). Se omite `ExtTable` en v1 para simplificar el formato y ahorrar 4 bytes por entrada.
*   **Bloque caliente de nombres (`names_blob`):** secuencia continua de nombres en UTF-8 separados por `\0` (un único bloque, sin copia en minúsculas; `Entry.name_len` excluye el `\0`, y `MmapIndex::open` valida `names_len <= u32::MAX as u64`). Al buscar, el motor escanea únicamente `names_blob` sin tocar las páginas de `Entry` salvo en las coincidencias reales. Un **índice de bloques** (`block_index`, donde `block_index[k]` guarda la última `entry_idx` con `name_offset <= k * 4 096`, es decir, la entrada que contiene el byte `k * 4 096`; `24 MiB / 4 096 × 4 B ≈ 24 KB` por millón de archivos) permite resolver el `entry_idx` de una coincidencia en O(1) amortizado.
*   **Mapa MFT denso en el servicio (`mft_map_{volume_guid}.bin`):** en lugar de `HashMap<u64, u32>` (20–48 MB en 1–2M archivos), el servicio indexa por el número de registro MFT de 48 bits usando un arreglo denso `Vec<u32>` (centinela `u32::MAX` para huecos vacíos) + `Vec<u16>` de número de secuencia (~6 MB por millón de archivos), con respaldo a un vector ordenado de pares `#[repr(C)] SparseMftEntry { frn: u64, entry_idx: u32, _pad: u32 }` (16 bytes, alineación 8) si el índice MFT máximo supera `2 * entry_count`. El archivo comienza con `MftMapHeader` (**48 bytes**, *little-endian*, `#[repr(C)]`, alineación 8): `magic: [u8; 8]` (`b"RSTMFT01"`), `version: u32` (`1`), `mode: u32` (`0 = denso`, `1 = disperso`), `count: u32`, `max_record_num: u32`, `usn_journal_id: u64`, `last_usn: i64`, `checksum_crc32: u32` (CRC32 sobre `0..40` concatenados con `48..EOF`), `_pad: u32`. En `mode = 0`, el cuerpo serializa `max_record_num + 1` entradas `u32` seguidas de `max_record_num + 1` entradas `u16` (sin *padding* intermedio, alineado a 2 bytes); en `mode = 1`, `count` estructuras `SparseMftEntry`. Al abrir, si `(usn_journal_id, last_usn)` no coinciden con `IndexHeader`, ambos archivos se reconstruyen desde `$MFT`.
*   **Integridad y manejo de `mmap`:** las lecturas de cabecera y `Entry` se validan con `bytemuck` (comprobando alineación, aritmética sin desbordamiento, `checksum_crc32` y validez UTF-8). Como solo `everything-service` abre el archivo, la compactación escribe un temporal, cierra su propio mapeo, reemplaza el archivo atómicamente y lo remapea sin bloqueos de clientes. Ante un archivo corrupto o versión incompatible, se elimina y se reconstruye desde `$MFT`.
*   **Reconstrucción de `Ubicación` y `Fecha de modificación`:**
    *   `Ubicación` se reconstruye en el servicio recorriendo `parent_idx` hasta la raíz (con tope `MAX_PATH_DEPTH = 256` contra ciclos) únicamente para las filas solicitadas en `QueryResult` (p. ej. 64 filas).
    *   `Fecha de modificación` se consulta en `everything-ui` mediante un hilo trabajador asíncrono (`GetFileAttributesExW`) sobre las filas visibles (descartando lotes obsoletos de desplazamiento), con caché LRU de **4 096 entradas** (clave `(u8, u32)` = `(drive_ascii, entry_idx)`, ~250–512 KB incluyendo sobrecarga de `LruCache`) invalidada al cambiar la generación del índice, mostrando `—` mientras carga.
*   **Compactación con *debounce*:** los eventos USN se leen con `ReturnOnlyOnClose = 1` (solo registros cerrados con `USN_REASON_CLOSE`) y se filtran a `USN_REASON_FILE_CREATE`, `USN_REASON_FILE_DELETE` (prevalece sobre `FILE_CREATE` si llegan juntos) y `USN_REASON_RENAME_NEW_NAME` aplicado directamente por `FileReferenceNumber` (actualizando nombre y `ParentFileReferenceNumber`; `RENAME_OLD_NAME` se ignora porque en NTFS no recibe `USN_REASON_CLOSE`), descartando `DATA_OVERWRITE`/`DATA_EXTEND`. Los cambios se acumulan en un *delta* interno del servicio y se compactan a disco cuando `deltas >= 4 000` **y** transcurren ≥ 60 s de inactividad, o al alcanzar el tope duro de `50 000` deltas, o durante `SERVICE_CONTROL_STOP`.

### 3. Motor de Consultas y Rendimiento (< 50 ms)

*   **Gramática v1:** espacio (`AND`), `|` (`OR`, mayor precedencia que el espacio, igual que Everything), `!` (`NOT` sobre un término), comillas exactas (`"..."`; comilla sin cerrar se trata como literal hasta el final), wildcards (`*`, `?`), `case:`, `ext:rs;toml` (múltiples extensiones separadas por `;`), `folder:` y `file:`. Alcance por defecto: nombre de archivo.
*   **Evaluador plano multihilo:** en lugar de un compilador a *bytecode*, la consulta se parsea a una estructura plana `Vec<OrClause>` (conjunción de disyunciones). El servicio escanea `names_blob` (más los deltas internos) en bloques de 65 536 entradas usando `std::thread::scope` (hasta `min(available_parallelism, 4)` hilos). Para coincidencia insensible a mayúsculas usa `memchr2` sobre el primer byte ASCII (minúscula/mayúscula) y comparación ASCII al vuelo; solo si un nombre contiene bytes `>= 0x80` aplica `to_lowercase()`.
*   **Consulta vacía y paginación:** una consulta vacía devuelve una ventana virtual `offset..offset+limit` sin asignar un `Vec<u32>` de millones de elementos. Un contador atómico `AtomicU64` realiza **cancelación cooperativa entre bloques** cuando llega un `Query` con `gen_id` superior.
*   **Ordenación:** orden por defecto de índice (MFT). Los encabezados de columna no ordenan globalmente en v1.

### 4. Interfaz Gráfica (`egui` + `eframe` sobre `glow` / OpenGL 2+)

*   **Viewport raíz único:** en lugar de dos viewports OpenGL independientes (que duplican contextos/swapchains y ocultaban el `HWND` secundario en `eframe`), `everything-ui` usa **un único viewport raíz** con `WindowMode::{Hidden, MainWindow, FloatingBar}`. Esto reduce el consumo GPU y garantiza acceso directo al `HWND` mediante `eframe::Frame::window_handle()`. Si `MainWindow` está abierta y se pulsa el atajo global, el viewport cambia a `FloatingBar` enfocando `TextEdit`; si se elige *Abrir buscador* en la bandeja, cambia a `MainWindow`.
*   **Iconos SVG pre-rasterizados y tipografía:**
    *   `crates/ui/build.rs` usa `resvg` y `tiny-skia` **solo en compilación** para rasterizar los 5 SVG activos (`close-fill.svg`, `magnifying-glass-bold.svg`, `more-2-line.svg`, `square-line.svg`, `subtract-line.svg`) a 1x (`24×24`/`30×30`) y 2x (`48×48`/`60×60`), limpiando atributos residuales de DarkReader, escalando su `viewBox` con `Transform::from_scale` y normalizando cada píxel a blanco con alfa recto (*unpremultiplied*) `(255, 255, 255, a)` para que `egui::Image::tint` funcione en temas oscuros y claros (cargado con `ColorImage::from_rgba_unmultiplied`). También genera el icono RGBA `32×32` de la bandeja desde `magnifying-glass-bold.svg`.
    *   `Figtree` (licencia OFL 1.1) se incrusta en **3 pesos estáticos** (`Regular`, `SemiBold`, `Bold`) registrados como `FontFamily::Name` independientes en `egui::FontDefinitions`.
*   **Ventana completa (`Ventana search`, `1102 × 690`, radio `28 px`, sin decoraciones, `with_transparent(true)`):**
    *   Arrastre desde la barra superior (`Nav bar and action window`) y redimensionamiento con `ViewportCommand::BeginResize` en bordes/esquinas de `6 px`.
    *   Menús v1: `Archivo` (*Abrir seleccionado*, *Reescanear índice*, *Cerrar a la bandeja*, *Salir*), `Ver` (*Cambiar a barra flotante*, *Alternar pantalla completa*), `Filtros` (*Todo*, *Solo carpetas*, *Solo archivos*), `Opciones` (*Configuración y temas…*).
    *   Controles de ventana: `more-2-line.svg`, `subtract-line.svg`, `square-line.svg` y `close-fill.svg` (interceptado con `ViewportCommand::CancelClose` para ocultar a la bandeja).
    *   Tabla virtualizada (`view list documents`) con columnas `Nombre`, `Ubicación` y `Fecha de modificación`, e `Info bar` conectada a `ScanProgress`, `IndexChanged` y errores.
*   **Barra flotante (`Barra de búsqueda`, `613 × 46` ↔ `613 × 465`, radio `24 px`):**
    *   Se oculta/muestra dinámicamente en la barra de tareas de Windows mediante `SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ...)` alternando `WS_EX_TOOLWINDOW` y `WS_EX_APPWINDOW` al cambiar entre `MainWindow` y `FloatingBar` (en `egui 0.30`, `with_taskbar` solo aplica al crear la ventana). Cuando la ventana está visible, se ejecuta `ShowWindow(hwnd, SW_HIDE)` → `SetWindowLongPtrW` → `ShowWindow(hwnd, SW_SHOW)` para que el Shell actualice el botón de la barra de tareas (o bien `ITaskbarList::DeleteTab`/`AddTab`).
    *   Se asigna tamaño fijo transparente `613 × 465` centrado horizontalmente en el monitor activo (tercio superior) y se anima únicamente la altura de la tarjeta interna (`240 ms` / `200 ms`, `ease-in-out`) para no realojar el *swapchain* OpenGL. Al cambiar la altura activa se ajusta la región de ventana con `SetWindowRgn` (`CreateRoundRectRgn` en **píxeles físicos** escalados por `pixels_per_point`, pasando **diámetros** `2 * radius`; liberar con `DeleteObject` solo si `SetWindowRgn` retorna `0`, ya que Windows asume la propiedad del `HRGN` en éxito). Al volver a `MainWindow`, se restablece con `SetWindowRgn(hwnd, HRGN::default(), true)` (`NULL`) para evitar recorte.
    *   En `Estado=Expandida`, cada fila muestra el nombre y la ruta abreviada (hasta 10 filas visibles con desplazamiento virtualizado).
    *   Al invocarse por atajo global, llama a `SetForegroundWindow` (sin `WS_EX_TOPMOST` permanente) y enfoca `TextEdit`. Al ocultarse en la bandeja, `EmptyWorkingSet` sugiere a Windows recortar páginas inactivas.
*   **Despertar desde reposo, instancia única y auto-arranque:**
    *   Dentro del *closure* `app_creator` de `eframe::run_native` (donde ya existe `cc.egui_ctx`), se registran `GlobalHotKeyEvent::set_event_handler`, `TrayIconEvent::set_event_handler` y `tray_icon::menu::MenuEvent::set_event_handler` llamando a `ctx.request_repaint()` para despertar el bucle de `eframe` cuando el viewport está oculto. Menú de bandeja: *Abrir buscador*, *Búsqueda rápida*, *Salir*.
    *   Mutex Win32 `Local\RustEverythingUI_SingleInstance` evita instancias duplicadas; si ya existe una instancia, la segunda llama a `PostMessageW(HWND_BROADCAST, msg, ...)` (con `msg = RegisterWindowMessageW("RustEverythingUI_RestoreMain")`, evitando `SendMessageW` para no bloquearse si otra ventana no responde) y termina. El `WNDPROC` de la primera instancia activa un `AtomicBool` y llama a `ctx.request_repaint()` para despertar el bucle de `eframe` desde `WindowMode::Hidden` y restaurar `MainWindow`.
    *   Configuración opcional `start_with_windows` (`true` por defecto) que registra `"<ruta>\everything-ui.exe" --minimized` en `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. Al iniciar con `--minimized`, la app arranca en `WindowMode::Hidden`; sin el flag, arranca en `WindowMode::MainWindow`.
*   **Shell de Windows (`shell_win32.rs`):**
    *   `Enter`/doble clic ejecuta `ShellExecuteW(NULL, "open", ...)` bajo usuario estándar. Si devuelve `ERROR_FILE_NOT_FOUND` o `ERROR_ACCESS_DENIED`, muestra el aviso en la vista activa.
    *   Clic derecho se ejecuta en el hilo propietario del `HWND`: `SHParseDisplayName` → `SHBindToParent` → `IShellFolder::GetUIObjectOf` → `CreatePopupMenu` → `QueryContextMenu(CMF_NORMAL)` → `context_menu_open = true` → `TrackPopupMenuEx(TPM_RETURNCMD | TPM_RIGHTBUTTON)` en `GetCursorPos` (píxeles físicos) → `InvokeCommand(CMINVOKECOMMANDINFOEX)` → `DestroyMenu` + `CoTaskMemFree` → `context_menu_open = false`. Submenús *owner-drawn* soportados mediante `IContextMenu2`/`IContextMenu3` reenviados desde el mismo `WNDPROC`. `CoInitializeEx(COINIT_APARTMENTTHREADED)` tolera `S_FALSE` y `RPC_E_CHANGED_MODE` (por `OleInitialize` de `winit`).
*   **Protocolo IPC (`\\.\pipe\rust_everything_ipc`):**
    *   Codificación `bincode = "1.3"`, prefijo `u32` *little-endian*, límite de trama `1_048_576` bytes (1 MiB).
    *   `FilterKind::{All, FoldersOnly, FilesOnly}` y `ResultRow { drive: u8, entry_idx: u32, name: String, parent_path: String, is_dir: bool }` (`(drive, entry_idx)` sirve además como clave de la caché LRU de fechas).
    *   `ClientRequest::{Status, Rescan, Query { gen_id: u64, text: String, offset: u32, limit: u32, filter: FilterKind }}`.
    *   `ServiceEvent::{StatusReply { total_entries: u64, scanning: bool, index_gen: u64 }, ScanProgress { drive: u8, percent: u8, entries: u64 }, IndexChanged { total_entries: u64, index_gen: u64 }, QueryResult { gen_id: u64, total_matches: u64, rows: Vec<ResultRow> }, Error { message: String }}`.
*   **Temas (`ThemeTokens`) y configuración (`config.toml`):**
    *   Presets exactos derivados de Figma (guardados en `%AppData%\RustEverything\config.toml` con `#[serde(default)]`):
        *   `DarkUnified`: `bg_window = "#1E1E1E"`, `bg_search_bar = "#212121"`, `text_search_bar = "#FFFFFF"`, `text_placeholder = "#FFFFFF80"`, `bg_header = "#FFFFFF14"`, `bg_info_bar = "#161616"`, `bg_row_selected = "#4760B280"`, `bg_row_hover = "#FFFFFF10"`, `divider = "#FFFFFF26"`, `text_primary = "#FFFFFF"`, `text_secondary = "#B3B3B3"`, `icon_tint = "#FFFFFF"`.
        *   `BlueFigmaUnified`: `bg_window = "#4760B2"`, `bg_search_bar = "#BFCEFF"`, `text_search_bar = "#1E1E1E"`, `text_placeholder = "#43434380"`, `bg_header = "#00000036"`, `bg_info_bar = "#2E3A61"`, `bg_row_selected = "#FFFFFF29"`, `bg_row_hover = "#FFFFFF14"`, `divider = "#FFFFFF26"`, `text_primary = "#FFFFFF"`, `text_secondary = "#E0E7FF"`, `icon_tint = "#FFFFFF"`.

### 5. Presupuesto Estimado de Memoria (Preliminar, Pre-Spike)

*(Estimaciones previas a medición en Fase 0 para **1 000 000 de archivos**. En Windows, el gestor de memoria aplica prefetching y recorta páginas `mmap` de forma oportunista según presión de RAM; por ello se separa la memoria privada controlable de la caché de archivos del sistema operativo).*

| Componente | Private Working Set (Estimado) | Notas |
| :--- | :--- | :--- |
| `everything-service` (mapa MFT denso + deltas + monitor USN) | 8–12 MB | En 2M archivos: ~14–18 MB. |
| `everything-ui` (`egui`/`eframe` + `glow` + fuentes + LRU 4 096) | 18–30 MB | Sujeto a driver ICD OpenGL (validar en Fase 0). |
| **Total Private Working Set (ventana abierta)** | **26–42 MB** | Meta: **≤ 50 MB** (reposo: **≤ 35 MB**). |
| *Referencia: páginas `mmap` compartidas (`index_*.bin`)* | *0–36 MB* | *~24 MB `names_blob` + ~12 MB `Entry` por 1M; ~72 MB en 2M.* |

--------------------------------------------------------------------------------

## Alternatives Considered

### Alternative A: Índice 100 % en Arena RAM Privada (sin `mmap`)

*   **Pros:** Evita *page faults* de disco tras la carga inicial y ofrece latencia independiente del almacenamiento.
*   **Cons:** La memoria privada crece linealmente con el total de archivos (~36 MB por millón entre nombres y nodos), superando los 50 MB de memoria privada en 2 000 000 de archivos (~72 MB solo en índice).
*   **Reason for Rejection:** Mantener el índice en archivos `mmap` dentro del servicio mantiene el *Private Working Set* dentro del presupuesto de 50 MB y permite que Windows gestione las páginas de caché.

### Alternative B: `mmap` Compartido entre `everything-service` y `everything-ui`

*   **Pros:** Permite ejecutar búsquedas en el proceso UI sin serializar filas por Named Pipe.
*   **Cons:** Exige un protocolo de replicación complejo entre procesos (traducción `FRN -> entry_idx`, `UsnOverlay` en la UI, rotación versionada `index_vN.bin` con `ACK`/GC por bloqueos de Windows, `EXCEPTION_IN_PAGE_ERROR` en la UI) y obliga a dejar `index_vN.bin` legible por cualquier usuario local en `%ProgramData%`.
*   **Reason for Rejection:** Ejecutar la búsqueda dentro de `everything-service` y enviar solo ~64 filas visibles por Named Pipe elimina todo el protocolo de sincronización distribuida y protege el archivo en disco bajo `LocalSystem`.

### Alternative C: Recorrido Estándar de Directorios (`jwalk`/`ReadDir`) + `ReadDirectoryChangesW`

*   **Pros:** No requiere privilegios de administrador ni servicio de Windows.
*   **Cons:** El escaneo inicial en 1–2 millones de archivos tarda decenas de segundos o minutos y no detecta cambios ocurridos mientras la aplicación estuvo cerrada.
*   **Reason for Rejection:** No cumple el objetivo de arranque y sincronización incremental vía `$MFT` + `USN Journal`.

### Alternative D: Interfaz Web en Tauri / Electron (WebView2)

*   **Pros:** Permite maquetar el diseño directamente con HTML y CSS.
*   **Cons:** Los procesos de WebView2 (Edge) consumen aproximadamente 80–150+ MB de RAM al abrir una ventana, sin cargar el índice.
*   **Reason for Rejection:** Incompatible con el objetivo de ≤ 50 MB de memoria privada.

### Alternative E: `egui` + `eframe` sobre `wgpu` (DirectX 12 / Vulkan)

*   **Pros:** Abstracción gráfica moderna compatible con DirectX 12 y Vulkan.
*   **Cons:** Incrementa el tamaño del binario y la sobrecarga de inicialización frente a OpenGL 2+.
*   **Reason for Rejection:** Se eligió `glow` (OpenGL 2+) para menor tamaño de binario y menor sobrecarga inicial (sujeto a validación del driver ICD en Fase 0).

### Alternative F: Win32 Nativo + Direct2D / DirectWrite (`windows-rs`)

*   **Pros:** Menor consumo de RAM en la capa gráfica (~5–15 MB) y control directo de ventanas sin dependencias OpenGL ICD.
*   **Cons:** Exige implementar y mantener manualmente el layout, el campo de texto editable (selección, IME, portapapeles), menús y animaciones.
*   **Reason for Rejection:** Mayor complejidad y tiempo de desarrollo inicial frente a `egui`/`eframe`, que cubre los controles personalizados con un consumo estimado dentro de 50 MB. Se mantiene como plan de respaldo si el *spike* de Fase 0 demuestra que los drivers ICD OpenGL exceden ~30 MB de memoria privada.

### Alternative G: `iced` (`tiny-skia` por software o `wgpu`)

*   **Pros:** Arquitectura reactiva en Rust puro con opción de renderizado por software.
*   **Cons:** Con `tiny-skia` el renderizado de `1102 × 690` aumenta el uso de CPU en desplazamientos rápidos y animaciones; con `wgpu` reintroduce el tamaño de binario descartado en la Alternativa E.
*   **Reason for Rejection:** Mayor coste de CPU en renderizado por software o mayor tamaño de binario con `wgpu` frente a `egui` sobre `glow`.

### Alternative H: Proceso Único Elevado (UAC / Tarea Programada) o Indexador Elevado Independiente

*   **Pros:** Evita registrar un servicio de Windows permanente.
*   **Cons:** El proceso único introduce riesgo de heredar privilegios de administrador a archivos/programas abiertos (y fallos UIPI de *drag-and-drop*) si falla la reducción de privilegios COM; el indexador independiente (`-index-as-admin`) muestra diálogos UAC recurrentes y deja de monitorear el USN Journal al cerrar sesión.
*   **Reason for Rejection:** El servicio de Windows + UI sin privilegios evita avisos UAC recurrentes y asegura que los archivos se abran siempre con el token del usuario estándar.

### Alternative I: Índices de Trigramas o FST para Búsqueda

*   **Pros:** Evitan escanear todo `names_blob` en consultas de 3+ caracteres.
*   **Cons:** Un FST exige reconstrucción completa ante deltas USN; un índice de trigramas suele igualar o superar el tamaño de `names_blob` y duplica el coste de escritura/memoria en compactaciones.
*   **Reason for Rejection:** En v1, el escaneo paralelo SoA de `names_blob` con `memchr2` cubre `< 50 ms` con menor complejidad y menor huella en disco.

--------------------------------------------------------------------------------

## Risks & Mitigations

| Riesgo / Modo de Fallo | Impacto | Detección y Mitigación |
| :--- | :--- | :--- |
| **Driver ICD OpenGL excede presupuesto de RAM (> 30 MB)** | Incumplimiento de meta `≤ 50 MB`. | Validar en **Fase 0 (*spike*)** antes de implementar las vistas. Si excede el presupuesto, pivotar la capa gráfica a `Win32 + Direct2D` (Alternativa F). |
| **Desbordamiento, reinicio o inactividad del USN Journal** (`ERROR_JOURNAL_ENTRY_DELETED`, `ERROR_JOURNAL_NOT_ACTIVE`, cambio de `usn_journal_id`) | Pérdida de cambios incrementales. | Si está inactivo, intentar crear con `FSCTL_CREATE_USN_JOURNAL`. Ante desbordamiento o cambio de ID, disparar reescaneo completo de `$MFT` en segundo plano mientras se sigue sirviendo el índice anterior con aviso en `Info bar`. |
| **Servicio detenido o no instalado** | `everything-ui` no puede consultar. | `pipe_client` reintenta con retroceso exponencial (`200 ms` → `5 s`) y muestra estado en `Info bar` (y mensaje en `Barra de búsqueda`) indicando ejecutar `everything-service install`. |
| **Archivo `index_{guid}.bin` o `mft_map_{guid}.bin` corrupto o versión incompatible** | Fallo al mapear o panic. | Validar `magic`, `version`, límites, alineación y `checksum_crc32` (y `MAX_PATH_DEPTH = 256` en rutas). Ante error, eliminar el archivo y reconstruir desde `$MFT`. |
| **Atajo global ocupado por otra aplicación** | `global-hotkey` falla al registrar. | Capturar el error, mantener funcional la bandeja y `Ventana search`, y mostrar aviso para reconfigurar el atajo en `...`. |
| **Ausencia de OpenGL 2+ (RDP/VM antiguas)** | La UI no inicia con `glow`. | Documentado como requisito mínimo de v1 (`Windows x86_64` con OpenGL 2+). Mostrar diálogo de error legible si falla la creación del contexto. |
| **Error al abrir archivo (`ShellExecuteW`)** | `ERROR_FILE_NOT_FOUND` (índice atrasado) o `ERROR_ACCESS_DENIED` (archivo de otro usuario). | Mostrar aviso no bloqueante en `Info bar` / `Barra de búsqueda` y mantener la barra abierta si falló. |
| **Deadlock o bloqueo al detener servicio** | SCM espera hasta *timeout*. | Usar `FILE_FLAG_OVERLAPPED` en `ConnectNamedPipe` y `FSCTL_READ_USN_JOURNAL`, invocando `CancelIoEx` al recibir `SERVICE_CONTROL_STOP`. |
| **Ráfagas masivas de archivos (`cargo build`, `npm install`)** | Desgaste SSD y picos de I/O. | Compactación con *debounce* (≥ 4 000 deltas y ≥ 60 s inactivos; tope duro 50 000) e ignorar `DATA_OVERWRITE`/`DATA_EXTEND`. |

--------------------------------------------------------------------------------

## Non-Functional Requirements

### Security & Privacy

*   **Límite de datos del servicio:** `everything-service` se ejecuta como `LocalSystem` únicamente para leer metadatos de `$MFT`/`USN Journal` y responder consultas de nombres/rutas. Nunca lee ni expone el contenido de los archivos ni ejecuta programas del usuario.
*   **Visibilidad de nombres sin filtrado por ACL (equipos compartidos):** debido a que el índice se construye desde `$MFT` y no mediante permisos por usuario, cualquier usuario local interactivo puede ver nombres y rutas de otros perfiles o carpetas restringidas (Windows deniega el acceso al intentar abrirlos). Esta limitación se imprimirá en la salida de `everything-service install` y se documentará en `README.md`.
*   **Protección del Named Pipe (`\\.\pipe\rust_everything_ipc`):** creado con `FILE_FLAG_FIRST_PIPE_INSTANCE` (primera instancia) y `PIPE_REJECT_REMOTE_CLIENTS` (evita acceso SMB remoto y *pipe squatting*). DACL/SACL exacta: `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x0012019b;;;IU)S:(ML;;NW;;;ME)` (acceso completo a `LocalSystem` y `Administrators`; `0x0012019b` concede lectura/escritura a usuarios interactivos locales de integridad *Medium* **excluyendo** `FILE_CREATE_PIPE_INSTANCE` `0x0004`, impidiendo que creen instancias secundarias falsas). API limitada a `Status`, `Rescan` (con *cooldown* de 60 s) y `Query`, reduciendo la superficie de ataque para escalada de privilegios.
*   **Protección del directorio de índice (`%ProgramData%\RustEverything\`):** ACL `D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)` (acceso exclusivo para `LocalSystem` y `Administrators`).
*   **UI sin privilegios:** `everything-ui` se ejecuta bajo el token estándar del usuario actual.

### Performance & Latency

*   *Private Working Set* combinado (`everything-service` + `everything-ui`): **≤ 50 MB** con ventana abierta y **≤ 35 MB** en reposo en la bandeja del sistema (1–2 millones de archivos).
*   Arranque posterior (con servicio activo o reinicio con 500 cambios USN pendientes): **< 500 ms**.
*   Latencia de consulta por pulsación sobre 1 000 000 de entradas: **< 50 ms** (cancelación cooperativa entre bloques).

### Rollout & Rollback

*   **Instalación:** copiar binarios y ejecutar `everything-service install` con elevación UAC (registra `SERVICE_AUTO_START`, crea `%ProgramData%\RustEverything\` con ACL estricta e imprime el aviso multiusuario).
*   **Actualización (*upgrade*):** detener servicio (`sc stop`), reemplazar binarios y reiniciar servicio. Si `index_{guid}.bin` cambia de versión, se elimina y reconstruye automáticamente; `config.toml` conserva compatibilidad mediante `#[serde(default)]`.
*   **Desinstalación y reversión (*rollback*):** ejecutar `everything-service uninstall` (detiene y elimina el servicio y borra `%ProgramData%\RustEverything\`; conserva `%AppData%\RustEverything\config.toml` y `HKCU\...\Run`, salvo que se pase `--purge-config`, el cual elimina `config.toml` y la entrada de auto-arranque en `HKCU\...\Run` del perfil de usuario que invoca el comando). Para revertir a una versión anterior, restaurar los binarios previos y reiniciar el servicio (que regenerará el índice si el formato difiere).

--------------------------------------------------------------------------------

## Additional Resources

*   Prototipo visual en Figma: [Everything-en-rust](https://www.figma.com/design/agQK2hInWgl9lHXqfm3Zgs/Everything-en-rust?node-id=0-1)
*   Iconos SVG locales: `icons everything/` (`close-fill.svg`, `magnifying-glass-bold.svg`, `more-2-line.svg`, `square-line.svg`, `subtract-line.svg`; `search-line.svg` y `search-outline.svg` permanecen sin incrustar como alternativas).

## Future Improvements

*   **Ordenación rápida global por fecha o tamaño:** ajuste opcional (desactivado por defecto) para almacenar timestamps `u32` (+4 MB/millón de archivos) o tamaños en el índice.
*   **Indexación de volúmenes no NTFS, USB *hot-plug* y red:** escaneo periódico opcional para FAT32/exFAT, USB y SMB.
*   **Panel de vista previa:** vista previa bajo demanda de texto e imágenes en `Ventana search`.
*   **Servidores remotos / IPC público:** servidor HTTP/ETP opcional para búsqueda en red local.
*   **Editor visual de tokens de color:** selector de color por token dentro de `settings_modal.rs` (v1 incluye los 2 presets unificados y edición directa de `config.toml`).

--------------------------------------------------------------------------------

## Detailed Implementation Plan

### Prerrequisitos de Entorno

1.  Instalar Rust (`rustup`, toolchain `x86_64-pc-windows-msvc`, `edition = "2021"`) junto con Visual Studio Build Tools / Windows SDK y verificar `rustc --version` y `cargo --version`.
2.  Descargar los 3 archivos `.ttf` de `Figtree` (licencia OFL 1.1: `Figtree-Regular.ttf`, `Figtree-SemiBold.ttf`, `Figtree-Bold.ttf`) y colocarlos en `assets/fonts/`. *(Durante Fase 0 se usa `default_fonts` de `egui`.)*

### Fases y Puntos de Control

*   **Fase 0 — Spike de Riesgo (RAM OpenGL + Lectura MFT):** prototipo mínimo con `eframe`/`glow` transparente (1 viewport con `SetWindowRgn`) y lectura `FSCTL_ENUM_USN_DATA` en `C:` para medir `PrivateWorkingSetSize` / *Working Set - Private* reales (y registrar `PrivateUsage` y `WorkingSetSize` como referencia). *Checkpoint:* confirmar si `eframe`/`glow` ≤ 30 MB de *Private Working Set*; de lo contrario, detener y pivotar a `Win32 + Direct2D`.
*   **Fase 1 — Workspace y `everything-core`:** archivos 1–10. *Checkpoint:* `cargo test -p everything-core`.
*   **Fase 2 — `everything-service`:** archivos 11–18. *Checkpoint:* `cargo test -p everything-service` (sin privilegios de administrador).
*   **Fase 3 — `everything-ui`:** archivos 19–34 (más `assets/fonts/` del ítem 35). *Checkpoint:* `cargo test -p everything-ui` y `cargo tree -p everything-ui -e normal` (confirmar ausencia de `wgpu`, `resvg` y `tiny-skia` en dependencias de ejecución).
*   **Fase 4 — Compilación Release y Verificación E2E:** `cargo build --workspace --release`, `clippy`, `fmt`, instalación en `C:\Program Files\RustEverything\` y ejecución de benchmarks/CUJs.

### Target Files to Create/Modify

1.  **`.gitignore` (Create)** — *Config:* ignorar `target/`, archivos temporales y `*.bin` (conservar `Cargo.lock` en control de versiones por tratarse de un workspace con binarios).
2.  **`Cargo.toml` (Create)** — *Workspace Root:* declarar `members = ["crates/core", "crates/service", "crates/ui"]`, `resolver = "2"`, dependencias compartidas (`serde = { version = "1", features = ["derive"] }`, `thiserror = "2"`, `windows = "0.58"`, `bincode = "1.3"`, `bytemuck = { version = "1", features = ["derive"] }`, `bitflags = "2"`, `memmap2 = "0.9"`, `memchr = "2"`, `crc32fast = "1"`, `tempfile = "3"`), y `[profile.release]` (`opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, orientado a velocidad y tamaño reducido de binario en disco).
3.  **`Cargo.lock` (Create / Generated)** — *Lockfile:* fijar versiones reproducibles del workspace.
4.  **`README.md` (Create)** — *Docs:* documentar prerrequisitos (Rust MSVC, OpenGL 2+, `Figtree`), compilación, instalación/desinstalación (`everything-service install` / `uninstall`) y aviso de visibilidad MFT en equipos multiusuario.
5.  **`crates/core/Cargo.toml` (Create)** — *Manifest (`everything-core`):* `edition = "2021"`, dependencias `memmap2`, `memchr`, `bytemuck`, `crc32fast`, `bitflags`, `serde`, `bincode`, `thiserror` (sin `toml` ni `sys-locale`); `[dev-dependencies]`: `tempfile`.
6.  **`crates/core/src/lib.rs` (Create)** — *Library Root:* exportar `format`, `query` e `ipc`.
7.  **`crates/core/src/format.rs` (Create)** — *Binary Format & SoA Reader/Writer:* definir `IndexHeader` (104 bytes, *little-endian*, `#[repr(C)]`, `Pod`/`Zeroable`), `Entry` (12 bytes, sin *padding*), `MftMapHeader` (48 bytes) y `SparseMftEntry` (16 bytes). Implementar `MmapIndex::open(path)` (validando `magic`, `version`, alineación, `names_len <= u32::MAX as u64`, aritmética sin desbordamiento y `checksum_crc32`), `write_index(...)`, `read_mft_map(path)` (verificando `usn_journal_id`/`last_usn` y `checksum_crc32`), `write_mft_map(...)`, `offset_to_entry_idx` vía `block_index` y `reconstruct_path(entry_idx, drive_letter, &mut String)` recorriendo `parent_idx` con límite `MAX_PATH_DEPTH = 256`.
8.  **`crates/core/src/query.rs` (Create)** — *Query Parser & Parallel Scanner:* parsear `AND` (espacio), `|` (`OR`, mayor precedencia), `!` (`NOT`), `"..."`, `*`, `?`, `case:`, `ext:rs;toml`, `folder:` y `file:` a `Vec<OrClause>`. Ejecutar escaneo paralelo sobre `names_blob` en bloques de 65 536 entradas usando `std::thread::scope` (hasta `min(available_parallelism, 4)` hilos), `memchr2` para ASCII y *fallback* `to_lowercase()` para bytes `>= 0x80`, con cancelación cooperativa entre bloques (`AtomicU64`). Devolver ventana virtual para consultas vacías.
9.  **`crates/core/src/ipc.rs` (Create)** — *IPC Protocol:* definir `ClientRequest`, `FilterKind`, `ServiceEvent`, `ResultRow`, constante `PIPE_NAME = r"\\.\pipe\rust_everything_ipc"` y `MAX_FRAME_BYTES = 1_048_576`. Implementar `write_frame` y `read_frame` con prefijo `u32` *little-endian* y `bincode::DefaultOptions::new().with_limit(...)`.
10. **`crates/core/tests/index_and_query_tests.rs` (Create)** — *Tests (`everything-core`):* probar ida y vuelta de serialización/`mmap`, cabecera truncada, `magic`/`version`/`checksum` inválidos, ciclo en `parent_idx` (detenido en 256), `reconstruct_path` anidado, precedencia `|` vs espacio, `!`, comillas sin cerrar, wildcards, `ext:rs;toml`, `folder:`/`file:`, `case:`, acentos Unicode (`ñ`, `á`), consulta vacía y cancelación cooperativa.
11. **`crates/service/Cargo.toml` (Create)** — *Manifest (`everything-service`):* `edition = "2021"`, `everything-core = { path = "../core" }`, `windows-service = "0.7"`, `tracing = "0.1"`, `tracing-subscriber = "0.3"`, `windows` con *features* (`Win32_Foundation`, `Win32_Storage_FileSystem`, `Win32_System_IO`, `Win32_System_Pipes`, `Win32_System_Ioctl`, `Win32_System_Threading`, `Win32_System_WindowsProgramming`, `Win32_System_Registry`, `Win32_Security`, `Win32_Security_Authorization`, `Win32_System_Services`); `[dev-dependencies]`: `tempfile`.
12. **`crates/service/src/lib.rs` (Create)** — *Library Root:* exponer `ntfs_parse`, `store` y `pipe_server` para permitir pruebas de integración desde `tests/`.
13. **`crates/service/src/main.rs` (Create)** — *Service CLI & Entrypoint:* parsear `std::env::args()` (`install`, `uninstall [--purge-config]`, `run`, `console`). Resolver `%ProgramData%` con `std::env::var_os("ProgramData")`. `install` registra `SERVICE_AUTO_START` como `LocalSystem`, crea `%ProgramData%\RustEverything\` con ACL `D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)` e imprime aviso multiusuario. `uninstall` detiene/elimina servicio y limpia `%ProgramData%\RustEverything\` (y con `--purge-config`, elimina `%AppData%\RustEverything\config.toml` y el valor en `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` del perfil invocador). `run` conecta con SCM; `console` ejecuta en primer plano para depuración.
14. **`crates/service/src/ntfs_parse.rs` (Create)** — *Pure NTFS Buffer Parser:* funciones puras sin *ioctls* para decodificar `USN_RECORD_V2`, filtrar metadatos internos (`record_num < 16` o prefijo `$`), y mapear razones USN (con `ReturnOnlyOnClose = 1`: `FILE_DELETE` prevalece sobre `FILE_CREATE`, `RENAME_NEW_NAME` actualiza nombre/padre por `FileReferenceNumber`, ignorando `RENAME_OLD_NAME`, `DATA_OVERWRITE` y `DATA_EXTEND`).
15. **`crates/service/src/ntfs.rs` (Create)** — *NTFS Volume Reader:* enumerar volúmenes NTFS fijos (`GetDriveTypeW == DRIVE_FIXED`), abrir con `CreateFileW` separando `dwDesiredAccess = GENERIC_READ` (reabriendo puntualmente con `GENERIC_READ | GENERIC_WRITE` solo si `FSCTL_CREATE_USN_JOURNAL` es necesario), `dwShareMode = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE` y `dwFlagsAndAttributes = FILE_FLAG_OVERLAPPED`. Todas las llamadas `DeviceIoControl` sobre el handle (`FSCTL_ENUM_USN_DATA`, `FSCTL_QUERY_USN_JOURNAL`, `FSCTL_CREATE_USN_JOURNAL` y `FSCTL_READ_USN_JOURNAL`) deben pasar un `OVERLAPPED` válido con evento y resolver `ERROR_IO_PENDING` mediante `GetOverlappedResult` (cancelable vía `CancelIoEx`). Escanear en dos pasadas (raíz FRN `5`, manejando hijos antes que padres) y manejar `ERROR_JOURNAL_NOT_ACTIVE` y `ERROR_JOURNAL_ENTRY_DELETED`.
16. **`crates/service/src/store.rs` (Create)** — *Per-Volume Index Store & Compactor:* gestionar `VolumeStore` por volumen NTFS (`MmapIndex` + mapa denso `mft_map_{guid}.bin` con *fallback* a vector ordenado + buffer de deltas USN). Ejecutar `query()` en paralelo entre volúmenes y devolver `QueryResult` paginado con rutas reconstruidas. Implementar escritura atómica y compactación con *debounce* (≥ 4 000 deltas y ≥ 60 s inactivos, tope duro 50 000 o al detener el servicio).
17. **`crates/service/src/pipe_server.rs` (Create)** — *Secured Named Pipe Server:* crear instancias con `PIPE_UNLIMITED_INSTANCES`, `FILE_FLAG_OVERLAPPED`, `PIPE_REJECT_REMOTE_CLIENTS`, `FILE_FLAG_FIRST_PIPE_INSTANCE` (primera instancia) y SDDL `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x0012019b;;;IU)S:(ML;;NW;;;ME)` (permitiendo pasar `Option<&str>` con descriptor por defecto `None` en pruebas sin administrador). Atender `Status`, `Rescan` (con *cooldown* de 60 s) y `Query`, emitiendo `ScanProgress` e `IndexChanged` a clientes conectados. Cancelar llamadas pendientes con `CancelIoEx` en `SERVICE_CONTROL_STOP`.
18. **`crates/service/tests/ipc_and_store_tests.rs` (Create)** — *Tests (`everything-service`, sin admin):* probar `ntfs_parse` con buffers sintéticos `USN_RECORD_V2` (`RENAME_NEW_NAME`, precedencia `FILE_DELETE` sobre `FILE_CREATE` y filtrado de `DATA_OVERWRITE`), creación/borrado/renombrado en `store.rs`, compactación atómica y desajuste `(usn_journal_id, last_usn)` entre `index` y `mft_map` en directorio temporal, *cooldown* de `Rescan`, rechazo de trama > 1 MiB y Named Pipe con nombre único y descriptor por defecto por test.
19. **`crates/ui/Cargo.toml` (Create)** — *Manifest (`everything-ui`):* `edition = "2021"`, `everything-core = { path = "../core" }`, `serde = { workspace = true }`, `eframe = { version = "0.30", default-features = false, features = ["glow", "default_fonts"] }`, `egui = "0.30"`, `egui_extras = "0.30"`, `toml = "0.8"`, `sys-locale = "0.3"`, `lru = "0.12"`, `tray-icon = "0.19"`, `global-hotkey = "0.6"`, `raw-window-handle = "0.6"`, `windows` (`Win32_Foundation`, `Win32_Security`, `Win32_UI_Shell`, `Win32_UI_Shell_Common`, `Win32_UI_WindowsAndMessaging`, `Win32_System_Com`, `Win32_System_IO`, `Win32_System_Memory`, `Win32_System_Threading`, `Win32_System_ProcessStatus`, `Win32_System_Registry`, `Win32_System_Time`, `Win32_Storage_FileSystem`, `Win32_Graphics_Gdi`); `[build-dependencies]`: `resvg = "0.44"`, `tiny-skia = "0.11"`; `[dev-dependencies]`: `tempfile`.
20. **`crates/ui/build.rs` (Create)** — *Build Script (SVG Pre-Rasterizer):* leer los 5 SVG activos desde `../../icons everything/` (`close-fill.svg`, `magnifying-glass-bold.svg`, `more-2-line.svg`, `square-line.svg`, `subtract-line.svg`), eliminar atributos `style`/`data-darkreader-*`, escalar `viewBox` con `Transform::from_scale` a 1x y 2x, normalizar cada píxel a blanco con alfa recto (*unpremultiplied*) `(255, 255, 255, a)` y escribir archivos RGBA crudos en `OUT_DIR` (incluyendo `tray_32.rgba`).
21. **`crates/ui/src/lib.rs` (Create)** — *Library Root:* exponer `config`, `i18n` y `state` para pruebas de integración desde `tests/`.
22. **`crates/ui/src/main.rs` (Create)** — *UI Entrypoint & `eframe::App`:* incluir `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`. Parsear `--minimized` (inicia en `WindowMode::Hidden`; de lo contrario `WindowMode::MainWindow`). Verificar Mutex `Local\RustEverythingUI_SingleInstance` (si ya existe, llamar a `PostMessageW(HWND_BROADCAST, RegisterWindowMessageW("RustEverythingUI_RestoreMain"), ...)` y salir). Inicializar COM (`CoInitializeEx(COINIT_APARTMENTTHREADED)` tolerando `S_FALSE`/`RPC_E_CHANGED_MODE`), cargar `AppConfig` e `i18n`, e invocar `eframe::run_native` con un único viewport raíz transparente. Dentro del *closure* `app_creator` (usando `cc.egui_ctx`), cargar `Figtree` (`FontFamily::Name`), crear la bandeja y el atajo global registrando `GlobalHotKeyEvent`, `TrayIconEvent` y `MenuEvent::set_event_handler` → `ctx.request_repaint()`, e iniciar `pipe_client` y `metadata`. Implementar `eframe::App` en este archivo.
23. **`crates/ui/src/config.rs` (Create)** — *Config & Theme Tokens:* definir `AppConfig`, `ThemePreset::{DarkUnified, BlueFigmaUnified}`, `ThemeTokens` (con los valores hex exactos de la Sección 4), `HotkeyConfig` (defecto `Alt+Space`), `LanguagePref::{Auto, Es, En}` y `start_with_windows: bool`. Resolver `%AppData%` con `std::env::var_os("APPDATA")` y cargar/guardar atómicamente en `%AppData%\RustEverything\config.toml` con `#[serde(default)]`.
24. **`crates/ui/src/i18n.rs` (Create)** — *Static Localization:* detectar idioma con `sys-locale` (en minúsculas: `tag == "es" || tag.starts_with("es-")` → español, respaldo inglés) y exponer `Strings` con tablas `&'static str` (`Ubicación`, `Fecha de modificación`, menús, bandeja y avisos).
25. **`crates/ui/src/state.rs` (Create)** — *Headless UI State Machine:* modelar `WindowMode`, `FloatingBarState`, `selected_row`, `query`, `context_menu_open`, transiciones de foco/cierre (`Esc`, pérdida de foco vacía vs. con texto, `X`, atajo global, apertura de resultado) y límites de navegación `↑` / `↓`.
26. **`crates/ui/src/icons.rs` (Create)** — *Icon Texture Loader:* incrustar los RGBA generados en `OUT_DIR` mediante `include_bytes!`, cargarlos una vez con `ColorImage::from_rgba_unmultiplied` y exponer sus `TextureHandle` y `tray_icon::Icon`.
27. **`crates/ui/src/pipe_client.rs` (Create)** — *Background IPC Client:* ejecutar un hilo secundario que abre `\\.\pipe\rust_everything_ipc` con `CreateFileW` (`FILE_GENERIC_READ | FILE_WRITE_DATA`, `FILE_FLAG_OVERLAPPED`) y reconexión con retroceso exponencial (`200 ms` → `5 s`), envía `ClientRequest` y recibe `ServiceEvent` solicitando `ctx.request_repaint()` solo cuando hay cambios visibles.
28. **`crates/ui/src/metadata.rs` (Create)** — *Async Metadata Worker & LRU Cache:* ejecutar un hilo trabajador dedicado que consulta `GetFileAttributesExW` solo para el último lote visible recibido (descartando lotes obsoletos), guarda resultados en `LruCache<(u8, u32), String>` de 4 096 entradas (~250–512 KB, invalidada por `index_gen`) y formatea `ftLastWriteTime` en hora local mediante `FileTimeToSystemTime` → `SystemTimeToTzSpecificLocalTime`.
29. **`crates/ui/src/shell_win32.rs` (Create)** — *Win32 Shell & WNDPROC Subclass:* implementar `open_file(path)` (`ShellExecuteW`), `show_context_menu(hwnd, path)` (flujo completo `SHParseDisplayName` → `IContextMenu` → `TrackPopupMenuEx(TPM_RETURNCMD | TPM_RIGHTBUTTON)` en `GetCursorPos` → `InvokeCommand` → limpieza), `set_taskbar_visible(hwnd, bool)` (`ShowWindow(SW_HIDE)` → `SetWindowLongPtrW` alternando `WS_EX_TOOLWINDOW`/`WS_EX_APPWINDOW` → `ShowWindow(SW_SHOW)` cuando está visible, o `ITaskbarList::DeleteTab`/`AddTab`), `set_card_region(hwnd, width, height, radius)` (`SetWindowRgn` con `CreateRoundRectRgn` en píxeles físicos y `2 * radius`; `DeleteObject` solo si retorna `0`) y `clear_card_region(hwnd)` (`SetWindowRgn(hwnd, HRGN::default(), true)` al volver a `MainWindow`), `WNDPROC` para `IContextMenu2`/`3` y `RustEverythingUI_RestoreMain` (`AtomicBool` + `ctx.request_repaint()`), `EmptyWorkingSet` al ocultar y sincronización de `start_with_windows` (`"<ruta>\everything-ui.exe" --minimized`) en `HKCU\...\Run`.
30. **`crates/ui/src/views/mod.rs` (Create)** — *Views Module:* declarar `main_window`, `floating_bar` y `settings_modal`.
31. **`crates/ui/src/views/main_window.rs` (Create)** — *Full Window View:* renderizar `Ventana search` (`1102 × 690`, radio `28 px`), arrastre superior, `BeginResize` (`6 px`), barra de menús, controles de ventana, `Search bar`, `section zone` (`Nombre`, `Ubicación`, `Fecha de modificación`), tabla virtualizada (`view list documents`) con `↑`/`↓` y `Info bar`.
32. **`crates/ui/src/views/floating_bar.rs` (Create)** — *Floating Bar View:* renderizar `Barra de búsqueda` dentro del viewport `613 × 465` con animación `240 ms` / `200 ms` (`ease-in-out`), botón `X` visible solo con texto, lista virtualizada de resultados y auto-foco en `TextEdit`.
33. **`crates/ui/src/views/settings_modal.rs` (Create)** — *Settings & Theme View:* implementar la vista abierta desde `...` para seleccionar preset de tema (`DarkUnified` / `BlueFigmaUnified`), capturar el atajo global, elegir idioma (`Auto` / `Español` / `English`) y alternar `start_with_windows`.
34. **`crates/ui/tests/ui_state_tests.rs` (Create)** — *Tests (`everything-ui`, pruebas de estado sin interfaz):* probar todos los casos de `Barra de búsqueda` (vacía + pérdida de foco → oculta; con texto + pérdida de foco → visible sin foco; `Esc` → oculta y limpia; `X` → limpia y colapsa sin ocultar; `context_menu_open` evita cierre; `Enter` exitoso → oculta y limpia; `Enter` fallido → permanece abierta; atajo global enfocada vs. sin foco), límites `↑`/`↓`, persistencia/corrupción de `config.toml` y `i18n` BCP-47 (`es-MX`, `en-US`, `fr-FR`).

35. **`assets/fonts/Figtree-{Regular,SemiBold,Bold}.ttf` (Add / External Asset)** — *Typography (OFL 1.1):* 3 pesos estáticos de `Figtree` incrustados en `crates/ui/src/main.rs` como `FontFamily::Name` independientes (si no existen durante Fase 0, se utiliza `default_fonts` de `egui`).

### Verification Plan

*   **Compilación y árbol de dependencias:**
    *   `cargo build --workspace --release`
    *   `cargo tree -p everything-ui -e normal` (confirmar que no aparecen `wgpu`, `resvg` ni `tiny-skia` en tiempo de ejecución).
*   **Análisis estático y formato:**
    *   `cargo clippy --workspace --all-targets -- -D warnings`
    *   `cargo fmt --all -- --check`
*   **Pruebas unitarias y de integración (sin administrador):**
    *   `cargo test --workspace` (cubriendo `everything-core`, `everything-service` y `everything-ui`).
*   **Verificación de rendimiento y memoria (Windows `x86_64`):**
    *   Copiar binarios a `C:\Program Files\RustEverything\`, ejecutar `everything-service install` y medir tras indexar un volumen NTFS fijo de referencia (**1 000 000 de entradas**):
        *   **Private Working Set combinado** (`PROCESS_MEMORY_COUNTERS_EX2::PrivateWorkingSetSize`, contador PDH `\Process(*)\Working Set - Private` o Administrador de tareas de ambos procesos): **≤ 50 MB** con ventana abierta y **≤ 35 MB** en reposo en la bandeja del sistema (registrar `PrivateUsage` y `WorkingSetSize` únicamente como métricas informativas aparte).
        *   **Arranque posterior** (cierre y reapertura con **500 cambios NTFS pendientes**): **< 500 ms** hasta resultados disponibles.
        *   **Latencia de búsqueda** por pulsación sobre **1 000 000 de entradas**: **< 50 ms**.
*   **Pruebas manuales E2E (CUJ 1–4B):**
    *   Verificar detección automática de idioma, cambio unificado de presets en `...`, navegación `↑`/`↓`, apertura con `Enter`/doble clic bajo usuario estándar (sin UAC), manejo de `ERROR_ACCESS_DENIED`, menú contextual nativo Win32 (incluyendo submenú *Abrir con*), y todos los casos de foco/cierre de `Barra de búsqueda` (`Esc`, pérdida de foco vacía, pérdida de foco con texto, `X`, `context_menu_open`, lanzamiento exitoso/fallido y atajo global).
