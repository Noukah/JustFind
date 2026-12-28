# JustFind v1.2–v1.4: Previsualización vía QuickLook, Árbol Inline de Carpetas y Productividad de Escritorio

*   **Author:** Noukah
*   **Status:** Proposed
*   **Date:** 2026-12-27

--------------------------------------------------------------------------------

## Overview

JustFind v1.1 establece el motor de búsqueda NTFS multivolumen sobre volúmenes NTFS fijos, la sincronización de animaciones a tasa nativa (`DwmFlush`), el ranking Top-K con plegado de diacríticos y la interfaz híbrida (`MainWindow` + `FloatingBar`) dentro de un presupuesto objetivo de **≤ 50 MB de RAM privada** (`PrivateMemorySize64` combinado entre `ntfs-index-service.exe` y `desktop-search-ui.exe`, sobre ~2.09M de entradas en el equipo objetivo).

Esta especificación define tres hitos incrementales verificables de forma independiente (cada uno medido contra el presupuesto de **≤ 50 MB** de RAM privada antes de avanzar al siguiente), sin duplicar programas que el usuario ya tiene instalados:

1.  **v1.2 — Previsualización externa vía Named Pipe de QuickLook:** Delega la vista previa de archivos a una instancia existente de QuickLook en Windows mediante su canal IPC estándar (`\\.\pipe\QuickLook.App.Pipe.<SID>`), con atajo personalizable (`Ctrl+Espacio` por defecto), evitando construir un visor propio en JustFind.
2.  **v1.3 — Expansión inline de carpetas (`folder_tree`) y conteo de elementos en carpeta:** Permite desplegar hijos directos de una carpeta dentro de `MainWindow` bajo demanda y mostrar en la `Info bar` de `MainWindow` y en el pie de `FloatingBar` cuántos elementos contiene la carpeta actualmente seleccionada.
3.  **v1.4 — Productividad en interfaz y empaquetado de publicación:** Añade *Drag & Drop* saliente nativo Win32, historial corto de 25 búsquedas recientes en `history.txt`, resaltado en la columna `Ubicación`, selección múltiple en `MainWindow`, exportación directa de resultados a `.csv` y `.txt`, licencias duales (`LICENSE-MIT` y `LICENSE-APACHE`) con aviso de terceros (`THIRD_PARTY_LICENSES`) y generación de hash SHA-256 para *GitHub Releases*.

## The Problem

1.  **Falta de previsualización compatible con el flujo existente (v1.2):**
    *   JustFind renderiza su interfaz en Direct2D puro, por lo que herramientas externas como QuickLook no pueden leer automáticamente la fila seleccionada mediante hooks de `SysListView32` o UI Automation.
    *   Construir un visor propio dentro de JustFind (decodificación WIC, lectores de texto y alojamiento COM `IPreviewHandler`) incrementa la complejidad, la superficie de ataque y el consumo de memoria para duplicar una función que QuickLook ya resuelve.
2.  **Navegación limitada sobre carpetas y ausencia de contexto inmediato (v1.3):**
    *   Al encontrar una carpeta en `MainWindow` o `FloatingBar`, el usuario debe abrir el Explorador de Windows solo para inspeccionar su contenido inmediato o saber si la carpeta está vacía o cuántos archivos contiene.
3.  **Fricción en tareas cotidianas con resultados encontrados (v1.4):**
    *   No se pueden arrastrar archivos encontrados hacia otras aplicaciones (Explorador, navegador, editor, mensajería), lo que obliga a revelar la carpeta primero.
    *   No existe historial de consultas recientes para repetir búsquedas frecuentes sin volver a escribirlas.
    *   Cuando una consulta incluye filtros de ruta (`docs/contrato`, `path:`), solo se resalta `Nombre` y no los segmentos coincidentes en `Ubicación`.
    *   `MainWindow` solo admite una fila seleccionada a la vez, impidiendo copiar varias rutas o arrastrar lotes de archivos, y no permite exportar la lista de resultados a `.txt` o `.csv`.
    *   El repositorio aún tiene pendientes los archivos de licencia (`LICENSE-MIT`, `LICENSE-APACHE`, `THIRD_PARTY_LICENSES`) y el hash SHA-256 para *GitHub Releases*.

## Goals

*   **Presupuesto de RAM privada (≤ 50 MB combinado en cada hito):** Mantener `ntfs-index-service.exe` + `desktop-search-ui.exe` en **≤ 50 MB** de `PrivateMemorySize64` en reposo tras completar v1.2, v1.3 y v1.4 de forma independiente, sin añadir motores web, visores embebidos, diálogos Shell en proceso (`IFileSaveDialog`) ni procesos auxiliares.
*   **Integración directa con QuickLook (v1.2):** Enviar la ruta seleccionada desde `MainWindow` o `FloatingBar` al Named Pipe por usuario `\\.\pipe\QuickLook.App.Pipe.<SID>` usando el protocolo `QuickLook.App.PipeMessages.Toggle|<ruta>` / `Switch|<ruta>` con atajo personalizable (`Ctrl+Espacio` por defecto), evitando que `FloatingBar` (`WS_EX_TOPMOST`) tape la ventana de QuickLook y reportando en la `Info bar` / pie de `FloatingBar` de forma no bloqueante si QuickLook no está abierto.
*   **Inspección de carpetas bajo demanda y conteo en `Info bar` y pie de `FloatingBar` (v1.3):**
    *   Desplegar en `MainWindow` los hijos directos de una carpeta en modo acordeón (una carpeta expandida a la vez, profundidad 1) mediante enumeración bajo demanda (`FindFirstFileW` con prefijo `\\?\`) con tope `MAX_INLINE_CHILDREN = 200` y 0 B en el servicio (0 KB persistentes en la UI tras colapsar).
    *   Mostrar en la `Info bar` de `MainWindow` y en el pie de `FloatingBar` el conteo exacto de contenido en memoria (`FolderChildCount`) únicamente cuando el elemento seleccionado (por teclado o ratón) sea una carpeta, sin bloquear el hilo de UI.
*   **Productividad nativa y entrega en GitHub (v1.4):**
    *   Habilitar *Drag & Drop* saliente (`DoDragDrop` con `CF_HDROP` vía `SHCreateShellItemArrayFromIDLists`) desde `MainWindow` y `FloatingBar`, con inicialización perezosa de OLE.
    *   Persistir un historial acotado a 25 consultas recientes en `%AppData%\NtfsFileSearch\history.txt`, accesible con `Alt+↓` en `MainWindow` y con `↓` o `Alt+↓` en `FloatingBar` compacto.
    *   Resaltar coincidencias de ruta en la columna `Ubicación` de `MainWindow` reutilizando los patrones de `Query::parse`.
    *   Soportar selección múltiple en `MainWindow` (`Ctrl+Clic`, `Shift+Clic`, `Shift+↑/↓`, `Ctrl+Shift+A`) indexada por ruta completa (`BTreeSet<String>`), coherente con copia de rutas, `Info bar` y *Drag & Drop*.
    *   Exportar los resultados actuales a `.csv` o `.txt` en un clic hacia `%USERPROFILE%\Downloads` en *streaming* sin *stat* de disco ni picos de RAM.
    *   Incluir licencia dual (`LICENSE-MIT`, `LICENSE-APACHE`), aviso de licencias de terceros (`THIRD_PARTY_LICENSES`) y generación automática de `dist\FileSearch-Setup.exe.sha256` en `scripts/build-installer.ps1`.

## Non-Goals

*   **Visor interno de archivos (`PreviewWindow`, WIC, `IPreviewHandler`) e integración con PowerToys Peek:** Fuera de alcance para evitar duplicar un visor externo ya instalado, reducir la superficie de ataque COM y mantener una sola ruta de integración IPC en v1.2 (`\\.\pipe\QuickLook.App.Pipe.<SID>`).
*   **Operadores de consulta por tamaño o fecha (`size:`, `dm:`):** Fuera de alcance para no almacenar metadatos de tamaño/fecha en el índice (+16–32 MB de RAM privada) ni ejecutar lecturas masivas de disco en consultas.
*   **Editor visual de exclusiones/omisiones en Configuración:** Fuera de alcance; `omission_patterns` se mantiene editable en `config.toml`.
*   **Evolución v2 fuera de búsqueda de archivos:** Lanzador de aplicaciones/ajustes, calculadora inline (`=`), comandos del sistema (`>`), cambiador de ventanas (`@`) e historial *frecency* quedan fuera de esta especificación.
*   **Expansión recursiva multinivel de carpetas (`depth > 1`) o índice padre→hijos en RAM:** `folder_tree` se limita a profundidad 1 y modo acordeón (una carpeta abierta a la vez).
*   **Búsqueda de contenido interno (*full-text search*) y soporte macOS/Linux:** Fuera de alcance en estas versiones.

## Open Questions

*   Ninguna pregunta abierta para el alcance v1.2–v1.4.

## Critical User Journeys (CUJs)

### CUJ 1: Previsualización rápida con QuickLook desde `MainWindow` o `FloatingBar` (v1.2)

*   **Given:** QuickLook está ejecutándose en segundo plano y el usuario tiene un archivo seleccionado en `MainWindow` o en `FloatingBar` expandida (consulta no vacía).
*   **When:** El usuario pulsa el atajo configurado de previsualización (`Ctrl+Espacio` por defecto).
*   **Then:** JustFind envía `QuickLook.App.PipeMessages.Toggle|<ruta_absoluta>` al Named Pipe `\\.\pipe\QuickLook.App.Pipe.<SID>` sin bloquear el hilo de UI; `FloatingBar` cede `HWND_TOPMOST` temporalmente para no tapar a QuickLook y permanece visible mientras la consulta no esté vacía; si QuickLook no está en ejecución, JustFind muestra un aviso temporal en la `Info bar` (o pie de `FloatingBar`) sin interrumpir la aplicación.

### CUJ 2: Inspección inline de carpeta y conteo en `Info bar` y pie de `FloatingBar` (v1.3)

*   **Given:** El usuario realiza una búsqueda en `MainWindow` o `FloatingBar` que devuelve al menos una carpeta.
*   **When:** El usuario selecciona una carpeta (con clic o flechas `↑`/`↓`) y, en `MainWindow`, pulsa `Alt+→` o hace clic en su chevron de expansión.
*   **Then:** La `Info bar` de `MainWindow` y el pie de `FloatingBar` muestran cuántos archivos y subcarpetas directos contiene esa carpeta (solo cuando el elemento seleccionado es carpeta), sin bloquear la navegación rápida; al expandirla en `MainWindow`, aparecen debajo sus hijos directos con sangría visual y línea guía vertical, cerrando cualquier otra carpeta expandida previamente.

### CUJ 3: Selección múltiple y *Drag & Drop* hacia otra aplicación (v1.4)

*   **Given:** El usuario tiene resultados abiertos en `MainWindow` (o un resultado en `FloatingBar`).
*   **When:** En `MainWindow` selecciona varios archivos con `Ctrl+Clic`, `Shift+Clic` o `Shift+↑/↓` y los arrastra fuera de la ventana hacia el Explorador de Windows, Discord o un editor (o pulsa `Ctrl+Shift+C` para copiar rutas).
*   **Then:** La aplicación destino recibe la lista completa de rutas mediante `CF_HDROP` / `SHCreateShellItemArrayFromIDLists` con efecto permitido `DROPEFFECT_COPY | DROPEFFECT_LINK`, la `Info bar` refleja `"N elementos seleccionados"`, y la selección se conserva al hacer scroll dentro de la consulta activa.

### CUJ 4: Reutilización de historial, resaltado en ruta y exportación directa (v1.4)

*   **Given:** El usuario ha ejecutado varias búsquedas recientes y abre JustFind con el cuadro de búsqueda vacío.
*   **When:** Pulsa `Alt+↓` en `MainWindow` (o `↓` en `FloatingBar` compacto) para elegir una búsqueda reciente con filtro de ruta (p. ej. `docs/contrato .pdf`), revisa los resultados y elige `Exportar a CSV` o `Exportar a TXT` en el menú **Archivo**.
*   **Then:** La consulta se restaura desde `history.txt`, `MainWindow` resalta las coincidencias tanto en `Nombre` como en los segmentos coincidentes de `Ubicación`, y la exportación escribe en *streaming* hacia `%USERPROFILE%\Downloads\JustFind_YYYYMMDD_HHMMSS.{csv|txt}` sin bloquear la interfaz ni cargar diálogos Shell en proceso.

--------------------------------------------------------------------------------

## Technical Plan (Architecture)

La arquitectura conserva los tres crates del workspace (`file-index-core`, `ntfs-index-service`, `desktop-search-ui`) sin añadir nuevos crates externos ni procesos auxiliares. Las extensiones se limitan al protocolo IPC en [`crates/core/src/ipc.rs`](../../crates/core/src/ipc.rs) (`FolderChildCount` y `ExportQuery`) y a *features* adicionales del crate `windows` ya enlazado en [`crates/ui/Cargo.toml`](../../crates/ui/Cargo.toml).

```text
+---------------------------------------------------------------------------------+
|                         desktop-search-ui (usuario estándar)                    |
|                                                                                 |
|  [v1.2 quicklook.rs]  ──> SID usuario -> \\.\pipe\QuickLook.App.Pipe.<SID>      |
|                           (Toggle / Switch en hilo dedicado, SECURITY_ANONYMOUS)|
|                                                                                 |
|  [v1.3 folder_tree.rs] ─> FindFirstFileW(\\?\) bajo demanda (acordeón depth=1)  |
|                           ExpandedFolder + selected_child + inline_scroll       |
|                                                                                 |
|  [v1.4 productividad] ──> selected_paths: BTreeSet<String> (cap 500)            |
|                       ──> dnd.rs: OLE perezoso + ShellItemArray -> BHID_DataObj |
|                       ──> history.txt: 25 consultas (Alt+Down / Down compacto)  |
|                       ──> format_helpers.rs: Query::parse -> resaltado Ubicación|
|                       ──> export.rs: streaming directo a Downloads (.csv/.txt)  |
|                                       │ Named Pipe (\\.\pipe\ntfs_index_ipc)    |
+---------------------------------------┼-----------------------------------------+
                                        v
+---------------------------------------------------------------------------------+
|                         ntfs-index-service (LocalSystem)                        |
|                                                                                 |
|  [pipe_server.rs]     ──> active_gen por conexión (aísla UI y exportación)      |
|  [store.rs]           ──> FolderChildCount (base + deltas con delta_idx estable)|
|                       ──> ExportQuery -> ExportChunk (<= 512 KB, 1 pasada)      |
+---------------------------------------------------------------------------------+
```

### Fase v1.2 — Previsualización externa vía Named Pipe de QuickLook (`desktop-search-ui`)

1.  **Cliente IPC de QuickLook ([`crates/ui/src/quicklook.rs`](../../crates/ui/src/quicklook.rs)):**
    *   Resuelve una sola vez el SID del usuario del proceso actual (`TokenUser`) para formar `\\.\pipe\QuickLook.App.Pipe.<SID>`.
    *   Opera sobre un único hilo dedicado con canal `mpsc` y coalescencia *latest-wins* para `Switch`, garantizando entrega ordenada sin bloquear el hilo de UI. Abre el pipe con `WaitNamedPipeW(..., 150)` y `CreateFileW` usando `SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS`, enviando `QuickLook.App.PipeMessages.{Toggle|Switch}|<ruta>\n`.
    *   Si el pipe no existe o vence el *timeout*, notifica el fallo mediante `WM_QUICKLOOK_STATUS` (estado booleano en `WPARAM`, sin `Mutex` auxiliar) para mostrar un aviso temporal (`status_toast`) en la `Info bar` de `MainWindow` o en el pie de `FloatingBar`.
2.  **Configuración, sesión y Z-order de `FloatingBar`:**
    *   `AppConfig` añade `preview_hotkey` (por defecto `Ctrl+Espacio`) y `preview_follow_selection` (por defecto `true`). Los tres selectores de atajo de la aplicación se unifican en `capturing_hotkey: Option<HotkeySlot>` dentro de `AppState`, y los avisos temporales en un único `status_toast: Option<(String, Instant)>`.
    *   `FloatingBar` solo dispara QuickLook cuando la consulta no está vacía (`FloatingPhase::Expanded`, donde `AppState::on_focus_lost` ya conserva visible la barra sin temporizador de gracia). Al disparar QuickLook desde `FloatingBar`, se retira temporalmente `HWND_TOPMOST` (`HWND_NOTOPMOST`) para no cubrir la vista previa y se restaura `HWND_TOPMOST` cuando `FloatingBar` recupera el foco o se vuelve a invocar.
    *   Cuando `preview_follow_selection` está activo y `preview_session_active == true`, los cambios de selección disparan un *debounce* de 50 ms que envía `Switch|<nueva_ruta>`. Al ocultarse `FloatingBar` o cerrarse `MainWindow`, `preview_session_active` vuelve a `false`. Para no recortar controles en ventanas cercanas a la altura mínima (`360 DIP`), `paint_settings_popover` recibe la altura de ventana `h`, acota su altura visible y soporta desplazamiento vertical interno con recorte (`PushAxisAlignedClip` + recorte de `hit_boxes` contra `panel_r`) cuando `h < 616 DIP`.

### Fase v1.3 — Conteo de archivos en carpetas y `folder_tree` (`core` + `service` + `ui`)

1.  **Conteo exacto en memoria (`FolderChildCount` en [`crates/core/src/ipc.rs`](../../crates/core/src/ipc.rs), [`crates/service/src/store.rs`](../../crates/service/src/store.rs), [`crates/service/src/pipe_server.rs`](../../crates/service/src/pipe_server.rs)):**
    *   Se añade el par IPC `ClientRequest::FolderChildCount { req_id, drive, entry_idx, index_gen }` → `ServiceEvent::FolderChildCountReply { req_id, drive, entry_idx, index_gen, files, dirs }`.
    *   Para evitar inestabilidad de índices en `deltas` (`HashMap`), cada `DeltaEntry` recibe un `delta_idx: u32` monotónico estable (reiniciado en `compact()`) indexado en `delta_idx_to_frn: HashMap<u32, u64>`.
    *   `VolumeStore::count_direct_children` valida `index_gen`, evalúa primero `entry.parent_idx == target_idx` y solo después `!deleted_base.contains(&(i as u32))`, y cuando `entry_idx >= base_len` (carpeta nueva o carpeta base renombrada en `deltas`) resuelve `frn` y cuenta **tanto** hijos en `deltas` (`d.parent_frn == frn`) **como** hijos activos en `entries` si `mft_map.lookup(frn)` devuelve el `old_base_idx` previo al renombrado.
    *   Dado que `pipe_server.rs` atiende tramas secuencialmente por conexión, la saturación se controla en el cliente: `PipeClient` coalescea `FolderChildCount` igual que `Query` (*latest-wins*), la UI aplica *debounce* de 100 ms y mantiene una caché acotada a 64 carpetas por `(drive, entry_idx)` que se vacía al cambiar `index_gen` o al alcanzar 64 entradas.
2.  **Presentación del conteo en `Info bar` y pie de `FloatingBar`:**
    *   Únicamente cuando la fila seleccionada es carpeta (`row.is_dir`) y el conteo está disponible en caché:
        *   Formato determinista: `"Vacía"` / `"Empty"` si `files == 0 && dirs == 0`; `"N archivos"` / `"N files"` (singular para `1`) si `dirs == 0`; `"M carpetas"` / `"M folders"` si `files == 0 && dirs > 0`; `"N archivos · M carpetas"` si ambos son `> 0`.
        *   En **`MainWindow` (`Info bar`):** aparece como segmento adicional junto a los metadatos de la carpeta.
        *   En **`FloatingBar` (pie de 26 px):** se antepone en la zona izquierda sustituyendo al contador global mientras una carpeta está seleccionada, reservando el ancho de los atajos de la derecha con truncado determinista por elipsis.
3.  **Árbol inline de carpetas ([`crates/ui/src/folder_tree.rs`](../../crates/ui/src/folder_tree.rs)):**
    *   Solo en `MainWindow`, modo acordeón (`depth = 1`, una sola carpeta expandida a la vez en `AppState::expanded_folder: Option<ExpandedFolder>` identificada por `parent_full_path: String`).
    *   Reutiliza `FileMeta` y el conversor `FILETIME` de [`crates/ui/src/metadata.rs`](../../crates/ui/src/metadata.rs) (promovido a `lib.rs` para acceso desde módulos de biblioteca). Enumera hijos directos en hilo asíncrono mediante `FindFirstFileW` con prefijo `\\?\` (escapando `\\?\UNC\`), descartando `.` y `..`, y **deteniéndose al encontrar `MAX_INLINE_CHILDREN + 1` (`201`) entradas** para evitar recorridos largos en carpetas masivas; ordena los hasta 200 hijos capturados (carpetas primero, luego archivos con `cmp_natural_folded`) y marca `has_more = true` para mostrar la fila final `"+ más — Abrir en Explorador"`.
    *   **Selección, scroll y teclado:** `ExpandedFolder` mantiene `selected_child: Option<usize>` e `inline_scroll: usize` (sin alterar `AppState::selected_row` para filas de resultados). Cuando una carpeta está expandida, `↑`/`↓` recorre `selected_child` ajustando `inline_scroll` si supera el área visible; si el usuario desplaza el scroll exterior (`wheel`/píldora) fuera de la carpeta expandida de modo que el padre sale de `state.rows`, la expansión se colapsa automáticamente. La expansión/colapso por teclado usa `Alt+→` / `Alt+←` (sin conflicto con `←`/`→` del cursor de búsqueda) además del clic en el chevron `14×14` a la izquierda del icono en `TableColumn::Name`.
    *   **Contrato de `InlineChildRow`:** almacena la ruta normalizada sin prefijo `\\?\` para compatibilidad con apps externas; soporta clic simple (selecciona y actualiza `Info bar`), doble clic / `Enter` (abrir archivo o carpeta), `Ctrl+Enter` (revelar), `Ctrl+Shift+C` (copiar ruta), atajo QuickLook (`Toggle`), clic derecho (`IContextMenu`) y *Drag & Drop*. La fila `InlineOverflow` solo abre la carpeta padre en el Explorador y queda excluida de copia, QuickLook y *Drag & Drop*.

### Fase v1.4 — Productividad en interfaz y empaquetado de publicación (`core` + `service` + `ui` + raíz)

1.  **Selección múltiple en `MainWindow` (`state.rs`, `shortcuts.rs`, `renderer.rs`, `main.rs`):**
    *   Se reemplaza cualquier índice volátil por `selected_paths: BTreeSet<String>` (rutas completas normalizadas, tope `MAX_MULTI_SELECT = 500`, mismo esquema de clave que `MetadataCache`) y `row_selection_anchor: Option<usize>` (evitando colisión con `sel_anchor` del texto de búsqueda).
    *   Al almacenarse por ruta completa, las selecciones `Ctrl+Clic` sobreviven al scroll, a refrescos `IndexChanged` y a expandir/colapsar `folder_tree`, e integran de forma uniforme `ResultRow` e `InlineChildRow`.
    *   `Shift+Clic` y `Shift+↑/↓` (`ShortcutCommand::ExtendSelection` en `shortcuts.rs`) seleccionan rangos dentro del lote cargado de 64 filas; `Ctrl+Shift+A` (`ShortcutCommand::SelectAllRows`) selecciona todas las filas del lote cargado (dejando `Ctrl+A` exclusivamente para seleccionar el texto de búsqueda sin introducir un foco dual ambiguo).
    *   Hacer clic simple sobre una fila ya incluida en `selected_paths` difiere el colapso a selección única hasta `WM_LBUTTONUP` (si no se inició un arrastre). Cuando `selected_paths.len() > 1`, se suprime el relleno deslizante `anim_sel_row` para evitar doble opacidad, la `Info bar` muestra `"N elementos seleccionados"`, `Ctrl+Shift+C` copia todas las rutas separadas por `\r\n`, y *Drag & Drop* arrastra el conjunto completo.
2.  ***Drag & Drop* saliente ([`crates/ui/src/dnd.rs`](../../crates/ui/src/dnd.rs)):**
    *   Inicializa OLE de forma perezosa (`OleInitialize(None)` en el primer arrastre; `OleUninitialize()` al cerrar si fue inicializado) manteniendo **0 MB** de sobrecarga OLE en arranque y reposo.
    *   Compara el movimiento del ratón en **píxeles físicos** contra `GetSystemMetrics(SM_CXDRAG)` / `SM_CYDRAG`. Al superar el umbral, extrae `Vec<String>` fuera del préstamo `RUNTIME`, llama a `ReleaseCapture()`, activa `suppress_focus_loss = true` e invoca `dnd::start_file_drag(&paths)` **fuera** de `RefCell` para evitar pánicos por reentrancia modal.
    *   Construye el `IDataObject` mediante **`SHCreateShellItemArrayFromIDLists(&pidls)` → `IShellItemArray::BindToHandler(None, &BHID_DataObject)`** (omitiendo PIDLs nulos si un archivo desapareció y liberando todos con `ILFree`), lo que soporta de forma nativa rutas de carpetas y volúmenes distintos (`C:` + `D:`) y sintetiza `CF_HDROP` + `CFSTR_SHELLIDLIST`.
    *   Fija `dwOKEffects = DROPEFFECT_COPY | DROPEFFECT_LINK` (sin `DROPEFFECT_MOVE`, evitando movimientos accidentales al soltar en el mismo volumen).
3.  **Historial corto de búsquedas recientes (`history.txt`):**
    *   Se almacena fuera de `config.toml` en `%AppData%\NtfsFileSearch\history.txt` (una consulta por línea, máximo `MAX_RECENT_QUERIES = 25`, deduplicado LRU con la más reciente en índice `0`, escritura atómica temp+rename) para no sobrescribir comentarios ni ediciones manuales de `omission_patterns` en `config.toml`.
    *   Registra consultas no vacías únicamente tras una acción explícita (abrir archivo, revelar en carpeta, `Enter` o transferir a `MainWindow`).
    *   Activación sin colisión: **`Alt+↓`** (`ShortcutCommand::OpenHistory`) en `MainWindow` (donde `↓` con búsqueda vacía navega la lista completa) y **`↓` o `Alt+↓`** en `FloatingBar` compacto (expandiendo la altura de `FloatingBar` en `sync_floating_height()` y pintando el historial dentro de `draw_floating_contents`). El desplegable permite desplazamiento por las 25 entradas, borrado individual (`Del`), cierre prioritario con `Esc` y acción `"Limpiar historial"` al pie.
4.  **Resaltado en la columna `Ubicación` ([`crates/ui/src/format_helpers.rs`](../../crates/ui/src/format_helpers.rs)):**
    *   `find_path_match_ranges(display_path, query)` recorre las cláusulas positivas de `Query::parse(query, FilterKind::All)` (`TermKind::Path` con su bandera `case_sensitive` y `TermKind::Drive`) para respetar `case:`, comillas (`"C:\Program Files"`), `!` y `C: | D:`, compartiendo el buscador de intervalos UTF-8 plegados con `find_query_match_ranges`.
5.  **Exportación directa en *streaming* ([`crates/ui/src/export.rs`](../../crates/ui/src/export.rs), `pipe_server.rs`, `store.rs`):**
    *   `pipe_server.rs` cambia `active_gen` de campo global de `ServerContext` a estado **por conexión** dentro de `handle_client`, aislando las consultas de la UI de cualquier conexión de exportación.
    *   Se añade el par IPC `ClientRequest::ExportQuery` → `ServiceEvent::ExportChunk { rows: Vec<ResultRow>, done: bool }` ejecutado en **una sola pasada en orden determinista de volumen/índice** en `MultiVolumeStore::export_query` (sin reordenar en memoria 100,000 filas ni usar columnas `Size`/`Modified` exclusivas de la UI), acotando cada trama a `≤ 512 KB` serializados para no superar nunca `MAX_FRAME_BYTES = 1 MiB` y hasta `MAX_EXPORT_ROWS = 100_000`. Al recibir `ExportQuery`, `handle_client` detiene y une `writer_thread` antes de escribir directamente al pipe (evitando carreras de entramado con *broadcasts*) y garantiza una trama terminal `done: true` incluso con 0 coincidencias; cerrar el pipe cancela el escaneo al instante.
    *   El menú **Archivo** añade `Exportar a CSV` y `Exportar a TXT`, que escriben en un hilo de fondo (con *snapshot* de la consulta, filtro y omisiones activas y guarda `export_in_progress`) hacia `%USERPROFILE%\Downloads\JustFind_YYYYMMDD_HHMMSS.{csv|txt}` (fallback a `%USERPROFILE%`), evitando cargar `IFileSaveDialog` en proceso.
    *   El formato `.csv` emite BOM UTF-8 (`\u{FEFF}`) fijo para compatibilidad con Excel y columnas derivadas directamente de `ResultRow` (`Nombre,Ubicacion,Tipo,RutaCompleta`) con escape RFC 4180 (cero lecturas `stat` de disco). El formato `.txt` escribe una ruta absoluta por línea en UTF-8. Al terminar, notifica mediante `WM_EXPORT_DONE` mostrando aviso en `Info bar`.
6.  **Licencia dual y entrega para *GitHub Releases* (`LICENSE-MIT`, `LICENSE-APACHE`, `THIRD_PARTY_LICENSES`, `Cargo.toml`, `scripts/build-installer.ps1`, `README.md`):**
    *   Añadir `LICENSE-MIT`, `LICENSE-APACHE` (copyright `Noukah`, 2026), `THIRD_PARTY_LICENSES` (aviso de fuente `Figtree` bajo SIL OFL 1.1 y activos SVG), `license = "MIT OR Apache-2.0"` en `[workspace.package]` de `Cargo.toml` y `license.workspace = true` en `crates/{core,service,ui}/Cargo.toml`.
    *   Extender `scripts/build-installer.ps1` para generar `dist\FileSearch-Setup.exe.sha256` en minúsculas UTF-8 sin BOM (`<hash>  FileSearch-Setup.exe`).

### Impacto estimado en memoria (RAM privada)

| Fase / Componente | Impacto estimado (`PrivateMemorySize64`) | Notas |
| :--- | :---: | :--- |
| **Base v1.1 (referencia en equipo objetivo, ~2.09M entradas)** | **~47 MB** *(objetivo ≤ 50 MB)* | Servicio + UI en reposo con `MainWindow` abierta |
| **v1.2 Cliente Named Pipe de QuickLook** | **~0 MB** | Un `String` con el SID en caché y un hilo dedicado sin buffers persistentes |
| **v1.3 `FolderChildCount` (servicio) + caché 64 carpetas (UI)** | **0 MB persistentes en servicio / < 10 KB UI** | Sin índice inverso en RAM; `delta_idx_to_frn` acotado a `deltas` activos |
| **v1.3 `folder_tree` (acordeón `depth = 1`, tope 200 hijos)** | **< 40 KB expandido / 0 KB colapsado** | Se libera `ExpandedFolder` al colapsar o cambiar consulta |
| **v1.4 Multi-selección, historial (`history.txt`), resaltado, export directo** | **< 200 KB** *(+0 MB OLE en reposo; `ole32.dll` solo tras primer arrastre)* | Sin `IFileSaveDialog` en proceso; exportación en *streaming* con `BufWriter` |
| **Total combinado objetivo (`1–2M` entradas)** | **≤ 50 MB** | Verificado empíricamente al cerrar cada fase (v1.2, v1.3, v1.4) |

--------------------------------------------------------------------------------

## Alternatives Considered

### Alternative A: Construir un visor de previsualización propio dentro de JustFind (`PreviewWindow` + WIC + `IPreviewHandler`)

*   **Pros:** Funciona sin requerir software externo instalado; control directo sobre el foco de ventana y el cierre de sesión.
*   **Cons:** Exige implementar decodificación de imágenes (WIC en hilo `COINIT_MULTITHREADED`), visor de texto UTF-8/UTF-16, detección de binarios y alojamiento COM aislado de `IPreviewHandler` para PDF/Office, incrementando el riesgo de fallos, la superficie de ataque y el consumo de memoria privada para replicar un visor que QuickLook ya proporciona.
*   **Reason for Rejection:** Descartado por complejidad, riesgo de seguridad y consumo de RAM frente a delegar la vista previa al Named Pipe de QuickLook (~0 MB extra y ~80 líneas de cliente IPC).

### Alternative B: Integrar PowerToys Peek CLI (`PowerToys.Peek.UI.exe`) o un adaptador dual QuickLook + Peek

*   **Pros:** Cubre usuarios que tengan PowerToys instalado en lugar de QuickLook.
*   **Cons:** `PowerToys.Peek.UI.exe` requiere lanzar un subproceso (rango estimado ~150–400 ms de latencia de arranque) y carece de un Named Pipe equivalente a `Switch` para actualizar la vista sin recrear la invocación; mantener dos proveedores externos duplica casos de foco, detección de ejecutables y manejo de errores.
*   **Reason for Rejection:** Descartado por latencia de arranque por proceso y sobrecarga de mantenimiento de dos integraciones externas con semántica de foco distinta; v1.2 se acota al Named Pipe estándar de QuickLook (`\\.\pipe\QuickLook.App.Pipe.<SID>`).

### Alternative C: Calcular el conteo de archivos en carpetas mediante `FindFirstFileW` en disco con tope `1,000+`

*   **Pros:** Cero cambios en `ntfs-index-service` y en el protocolo IPC; coincide exactamente con los permisos NTFS del usuario estándar y reutiliza `folder_tree.rs`.
*   **Cons:** Genera E/S de disco cada vez que el usuario selecciona una carpeta (latencia perceptible en HDD dormidos o carpetas extensas) y trunca el conteo en un límite superior fijo (`1,000+`) en lugar de mostrar la cifra exacta.
*   **Reason for Rejection:** Descartado para priorizar conteos exactos sin lecturas de disco ni límite fijo de conteo mediante `FolderChildCount` en memoria sobre `ntfs-index-service`.

### Alternative D: Mantener un índice inverso padre→hijos permanente o sección adicional en `index_{guid}.bin` (formato v2)

*   **Pros:** Reduce `FolderChildCount` a consulta `O(1)` o `O(log D)` sin recorrer `entries`.
*   **Cons:** Un índice inverso en RAM añade ~8–16 MB de memoria privada sobre ~2M de entradas (poniendo en riesgo el límite de ≤ 50 MB); añadir una tabla pre-agregada en `index_{guid}.bin` exige romper la versión del formato binario en disco, forzar reindexado completo y mantener contadores incrementales de padre con estado en `apply_usn` ante renombrados, borrados y exclusiones `$Extend`.
*   **Reason for Rejection:** Descartado por presupuesto de memoria y complejidad de mantenimiento: un escaneo lineal sobre `entries` (rango estimado ~2–5 ms en memoria sobre ~2M entradas) protegido con *debounce* de 100 ms, coalescing en `PipeClient` y caché de 64 carpetas en UI evita tocar el formato binario y mantiene 0 MB persistentes extra.

### Alternative E: Enumerar los hijos de `folder_tree` desde `ntfs-index-service` en lugar de `FindFirstFileW` en disco

*   **Pros:** Evita lectura de disco al expandir una carpeta y coincide exactamente con el conteo MFT de `FolderChildCount`.
*   **Cons:** Exige transferir listas de hasta 200 filas por IPC, ignora permisos ACL del usuario estándar (mostrando archivos de carpetas restringidas desde `LocalSystem`) y requiere llamadas adicionales de `MetadataCache` en disco de todos modos para mostrar tamaño y fecha de cada hijo.
*   **Reason for Rejection:** Descartado porque `FindFirstFileW` con tope `MAX_INLINE_CHILDREN + 1` devuelve nombres, tamaños y fechas de modificación en una única pasada bajo los permisos reales del usuario estándar en un rango estimado de ~1–5 ms en SSD.

### Alternative F: Persistir `recent_queries` dentro de `config.toml`

*   **Pros:** Un único archivo en `%AppData%\NtfsFileSearch`.
*   **Cons:** `config.toml` es editado manualmente por el usuario (p. ej. `omission_patterns`); reescribirlo en cada confirmación de búsqueda destruye comentarios, altera el formato y genera escrituras de configuración innecesarias.
*   **Reason for Rejection:** Descartado por separación de responsabilidades; extraer el historial a un archivo hermano `history.txt` (~1 KB) protege `config.toml` y simplifica el borrado de privacidad (`Limpiar historial`).

### Alternative G: Usar `IFileSaveDialog` en proceso para exportar resultados y `SHCreateDataObject` o `IDataObject` manual para *Drag & Drop*

*   **Pros:** `IFileSaveDialog` permite elegir cualquier carpeta destino manualmente; `IDataObject` manual evita llamadas a `SHCreateShellItemArrayFromIDLists`.
*   **Cons:** Invocar `IFileSaveDialog` en proceso carga `explorerframe.dll` y extensiones Shell de terceros, incrementando `PrivateMemorySize64` en un rango estimado de **+15–35 MB** permanentes (incumpliendo ≤ 50 MB tras una sola exportación) e introduce reentrancia modal sobre `RUNTIME`. Por su parte, `SHCreateDataObject` exige un único directorio padre (falla al arrastrar resultados de carpetas/discos distintos) e implementar `IDataObject` manual añade complejidad `unsafe`.
*   **Reason for Rejection:** Descartado por impacto irreversible en RAM privada e incompatibilidad multi-carpeta; la exportación directa a `%USERPROFILE%\Downloads` mantiene 0 MB de sobrecarga Shell y `SHCreateShellItemArrayFromIDLists` → `BindToHandler(BHID_DataObject)` resuelve el arrastre multi-carpeta de forma nativa.

### Alternative H: Incluir operadores de consulta por tamaño/fecha (`size:`, `dm:`) y editor visual de exclusiones/omisiones

*   **Pros:** Permite filtrar por tamaño o fecha directamente en la sintaxis de consulta y editar `omission_patterns` sin abrir `config.toml`.
*   **Cons:** Evaluar `size:`/`dm:` sobre ~2M de entradas exige almacenar metadatos en el índice (+16–32 MB de RAM privada, superando el presupuesto) o realizar cientos de miles de lecturas de disco por consulta; el editor visual añade formularios de mantenimiento sobre un popover sin scroll.
*   **Reason for Rejection:** Descartado por impacto en el presupuesto de RAM privada y alcance de UI; ambos quedan fuera de v1.2–v1.4.

--------------------------------------------------------------------------------

## Risks & Mitigations

| Riesgo | Impacto | Mitigación |
| :--- | :--- | :--- |
| **Reentrancia `RefCell` en `RUNTIME` durante el bucle modal de `DoDragDrop` (v1.4)** | Pánico en tiempo de ejecución si llega `WM_PIPE_EVENT` o `WM_PAINT` mientras `RUNTIME` sigue prestado mutablemente. | Extraer `Vec<String>` fuera del `borrow_mut()`, ejecutar `ReleaseCapture()`, activar `suppress_focus_loss = true` e invocar `dnd::start_file_drag` estrictamente fuera de `RUNTIME.with(...)`. |
| **`FloatingBar` (`WS_EX_TOPMOST`) tapa la ventana de QuickLook (v1.2)** | El usuario pulsa `Ctrl+Espacio` en `FloatingBar` y la barra queda por encima de la vista previa. | Ceder `HWND_NOTOPMOST` al disparar `Toggle` desde `FloatingBar` y restaurar `HWND_TOPMOST` en `WM_SETFOCUS` o en la siguiente invocación global. |
| **Desincronización unidireccional de `preview_session_active` o conflicto IME de `Ctrl+Espacio` (v1.2)** | Cerrar QuickLook desde su propia `X` deja activa la bandera local; en teclados CJK `Ctrl+Espacio` alterna el IME o filtra un espacio en `WM_CHAR`. | Suprimir `WM_CHAR`/`WM_SYSCHAR` al disparar `preview_hotkey`; permitir reasignar el atajo en Configuración y desactivar `preview_follow_selection` en un clic; reiniciar `preview_session_active = false` al ocultar/cerrar ventanas o ante fallo del pipe. |
| **Desbordamiento del popover de Configuración en ventanas pequeñas (v1.2)** | Añadir los dos controles de QuickLook eleva `content_h` a `584.0 DIP`, recortando botones en ventanas redimensionadas hacia `360 DIP`. | Pasar `h: f32` a `paint_settings_popover`, acotar la altura visible a `min(584.0, h - pad * 2.0)`, aplicar desplazamiento vertical interno con `PushAxisAlignedClip` cuando `h < 616 DIP` e intersectar cada `RectF` contra `panel_r` antes de empujarlo a `hit_boxes`. |
| **Divergencia MFT (`LocalSystem`) vs disco (usuario estándar) en `FolderChildCount` vs `folder_tree` (v1.3)** | *Junctions*, *hardlinks* (`WinSxS`) o carpetas con ACL restringidas muestran un conteo MFT distinto al desplegable de `FindFirstFileW` (o `ERROR_ACCESS_DENIED`). | Mostrar `ERROR_ACCESS_DENIED` como fila informativa `"Sin permiso de lectura"` en `folder_tree`, mantener `depth = 1` sin seguir *junctions* en bucle y documentar que el conteo refleja las entradas directas indexadas en NTFS. |
| **Páginas frías en `Entry` durante `FolderChildCount` y latencia en carpetas renombradas (v1.3)** | Escaneos frecuentes sobre 2M de `Entry` (~24 MB) aumentan el *working set* o devuelven `0` en carpetas renombradas. | Aplicar *debounce* de 100 ms, coalescing *latest-wins* en `PipeClient`, caché de 64 carpetas en UI, orden de predicado `parent_idx == target` antes de `deleted_base.contains`, y resolución de `old_base_idx` vía `mft_map.lookup(frn)` para carpetas renombradas. |
| **Aislamiento de exportación y límite de 1 MiB por trama IPC (v1.4)** | Una exportación masiva podría cancelar búsquedas de la UI o exceder `MAX_FRAME_BYTES`. | Aislar `active_gen` por conexión en `pipe_server.rs`, usar `ExportQuery` → `ExportChunk` con tope de `≤ 512 KB` por trama sobre conexión dedicada e ignorar *broadcasts* en el cliente de exportación. |
| **Instalador sin firma digital (SmartScreen) y cumplimiento de licencias de terceros (v1.4)** | Windows SmartScreen advierte al ejecutar `.exe` sin certificado EV; distribuir `Figtree` exige aviso SIL OFL 1.1. | Publicar `dist\FileSearch-Setup.exe.sha256` en *GitHub Releases* para verificación de integridad e incluir `THIRD_PARTY_LICENSES` en el repositorio. |

--------------------------------------------------------------------------------

## Non-Functional Requirements

*   **Memoria (RAM privada):** El proceso combinado `ntfs-index-service.exe` + `desktop-search-ui.exe` debe permanecer en **≤ 50 MB** de `PrivateMemorySize64` en reposo con `MainWindow` abierta sobre ~2M de entradas al finalizar cada fase (v1.2, v1.3 y v1.4).
*   **Latencia y fluidez de UI:**
    *   La escritura en el Named Pipe de QuickLook (`v1.2`) se ejecuta fuera del hilo Win32 de mensajes con `WaitNamedPipeW` acotado a 150 ms.
    *   `FolderChildCount` (`v1.3`) aplica *debounce* de 100 ms en UI y coalescing *latest-wins* en `PipeClient` para que mantener pulsada `↓` no acumule peticiones obsoletas ni degrade la respuesta de escritura.
    *   La exportación `.csv`/`.txt` (`v1.4`) corre en un hilo de fondo leyendo tramas `ExportChunk` (`≤ 512 KB`) y escribiendo en *streaming* con `BufWriter` sin llamadas `stat` a disco.
*   **Seguridad y permisos:**
    *   `desktop-search-ui.exe` permanece sin privilegios elevados; el pipe de QuickLook se construye únicamente con el SID del token del proceso actual (`TokenUser`) y se abre con `SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS` para impedir suplantación de token.
    *   `folder_tree` (`v1.3`) enumera carpetas con los permisos del usuario estándar usando prefijo `\\?\` y profundidad fija `depth = 1`.
    *   La exportación `.csv` serializa todos los campos con escape estricto RFC 4180 (conservando rutas crudas entre comillas cuando contienen `,`, `"` o saltos de línea) y BOM UTF-8 (`\u{FEFF}`).
*   **Compatibilidad retroactiva:**
    *   Los nuevos campos de `AppConfig` (`preview_hotkey`, `preview_follow_selection`) heredan valores por defecto válidos (`Ctrl+Espacio` y `true`) al cargar archivos `config.toml` de v1.1.
    *   Los nuevos mensajes IPC (`FolderChildCount`, `ExportQuery`) se añaden al final de `ClientRequest` / `ServiceEvent`; el instalador actualiza servicio y UI conjuntamente.

--------------------------------------------------------------------------------

## Additional Resources

*   Diseño base v1 del indexador NTFS: [`ntfs-file-indexer-design.md`](./ntfs-file-indexer-design.md)
*   Diseño consolidado v1.1: [`file-search-refinements-and-preview.md`](./file-search-refinements-and-preview.md)
*   Repositorio oficial y protocolo Named Pipe de QuickLook para Windows: [QL-Win/QuickLook (`PipeServerManager.cs`)](https://github.com/QL-Win/QuickLook)

## Future Improvements

*   **Evolución v2 fuera de búsqueda de archivos:** Lanzador de aplicaciones y ajustes de Windows, calculadora/conversor inline (`=`), comandos rápidos del sistema (`>`), cambiador de ventanas abiertas (`@`) e historial *frecency*.
*   **Adaptador opcional para PowerToys Peek:** Reconsiderable solo si en el futuro se solicita soporte para usuarios sin QuickLook.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

El plan se organiza en **3 fases secuenciales (v1.2, v1.3 y v1.4)** en una lista unificada de archivos. Cada fase deja el workspace compilable, sin errores en `cargo clippy --workspace --all-targets -- -D warnings` y con el 100 % de `cargo test --workspace` aprobado.

---

### Fase v1.2 — Previsualización externa vía Named Pipe de QuickLook

#### 1. `crates/ui/Cargo.toml` (Modify)

*   **Type / Scope:** Manifest & Win32 feature flags (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Añadir `"Win32_Security_Authorization"` (para `ConvertSidToStringSidW`) y `"Win32_System_Pipes"` (para `WaitNamedPipeW`) en la lista de *features* de `windows`.

#### 2. `crates/ui/src/lib.rs` (Modify)

*   **Type / Scope:** Library crate exports (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Exportar `pub mod quicklook;` (en v1.3 se añaden `pub mod metadata;` y `pub mod folder_tree;`, y en v1.4 `pub mod export;`) para compartir tipos con `state.rs`, `main.rs`, `renderer.rs` y `crates/ui/tests/ui_state_tests.rs` sin duplicar módulos en el binario.

#### 3. `crates/ui/src/quicklook.rs` (Create)

*   **Type / Scope:** QuickLook Named Pipe client (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Definir `pub const WM_QUICKLOOK_STATUS: u32 = WM_USER + 6;` y `pub enum QuickLookCommand { Toggle, Switch }`.
    *   Implementar funciones puras testeables:
        *   `pub fn format_pipe_name(sid: &str) -> String` → `\\.\pipe\QuickLook.App.Pipe.{sid}`.
        *   `pub fn format_pipe_message(cmd: QuickLookCommand, path: &str) -> String` → `QuickLook.App.PipeMessages.{Toggle|Switch}|{path}\n`.
    *   Implementar `resolve_current_user_sid() -> Result<String, String>` usando `GetCurrentProcess`, `OpenProcessToken(TOKEN_QUERY)`, `GetTokenInformation(TokenUser)` y `ConvertSidToStringSidW` (liberando con `LocalFree`).
    *   Implementar `pub struct QuickLookClient` con métodos `pub fn new(hwnd_raw: usize) -> Self` y `pub fn send(&self, cmd: QuickLookCommand, path: String)`:
        *   Hilo dedicado sobre `mpsc::Receiver<(QuickLookCommand, String)>` que coalescea mensajes `Switch` pendientes (conservando el más reciente).
        *   Resuelve y guarda en caché el nombre del pipe una sola vez; si falla la resolución de SID, o si `WaitNamedPipeW(pipe_w, 150).as_bool()` es `false` (`GetLastError()` devuelve `ERROR_FILE_NOT_FOUND` / `ERROR_SEM_TIMEOUT` / `ERROR_PIPE_BUSY`), o si `CreateFileW(pipe_w, GENERIC_WRITE.0, ..., SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS, ...)` / `WriteFile` falla, cierra el handle si se abrió y envía `PostMessageW(hwnd, WM_QUICKLOOK_STATUS, WPARAM(0), LPARAM(0))` (sin `Mutex` auxiliar).

#### 4. `crates/ui/src/config.rs` (Modify)

*   **Type / Scope:** Persistent user configuration (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Añadir `pub fn HotkeyConfig::default_preview() -> Self` devolviendo `Ctrl+Space` (`ctrl: true, alt: false, shift: false, key: "Space"`).
    *   Añadir `fn default_true() -> bool { true }` y los campos en `AppConfig`:
        *   `#[serde(default = "HotkeyConfig::default_preview")] pub preview_hotkey: HotkeyConfig`
        *   `#[serde(default = "default_true")] pub preview_follow_selection: bool`
    *   Inicializar ambos en `AppConfig::default()`.

#### 5. `crates/ui/src/state.rs` (Modify)

*   **Type / Scope:** UI state machine (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Reemplazar `capturing_hotkey: bool` y `capturing_open_main_hotkey: bool` por `pub enum HotkeySlot { GlobalFloating, OpenMain, Preview }` y `pub capturing_hotkey: Option<HotkeySlot>` en `AppState`.
    *   Añadir `pub preview_session_active: bool` (restablecido a `false` en `on_escape` al ocultar, `on_launch_result(true, _)`, y en cualquier transición a `WindowMode::Hidden`).

#### 6. `crates/ui/src/i18n.rs` (Modify)

*   **Type / Scope:** Spanish & English UI strings (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Añadir campos `&'static str` en `Strings`, `ES` y `EN`:
        *   `settings_preview_hotkey`: `"Vista previa (QuickLook)"` / `"QuickLook preview"`
        *   `settings_preview_follow`: `"Seguir selección en QuickLook"` / `"Follow selection in QuickLook"`
        *   `status_quicklook_missing`: `"QuickLook no está abierto"` / `"QuickLook is not running"`

#### 7. `crates/ui/src/renderer.rs` & `crates/ui/src/main.rs` (Modify)

*   **Type / Scope:** Settings UI, unified toast, hotkey dispatch & `FloatingBar` Z-order (`desktop-search-ui`).
*   **Proposed Changes:**
    *   En `renderer.rs`:
        *   Reemplazar el parámetro `copied_toast: bool` de `paint` y `paint_floating_layered` por `toast_text: Option<&str>` (renderizado en la `Info bar` de `MainWindow` y en el pie de `FloatingBar`).
        *   Añadir `h: f32` y `settings_scroll: f32` a `paint_settings_popover`, reservar 68 DIP adicionales (`content_h = 584.0` — fila de `SettingsPreviewHotkey` + fila de `SettingsTogglePreviewFollow` con márgenes estándar), acotar la altura visible del panel a `panel_h = 584.0_f32.min((h - pad * 2.0).max(160.0))` y `my = (anchor.y + anchor.h + 6.0 + slide_y).min((h - panel_h - pad).max(pad))`, aplicando `PushAxisAlignedClip` + desplazamiento `-settings_scroll` cuando `panel_h < 584.0`, e intersectando cada `RectF` de control con `panel_r` (omitiendo intersecciones vacías) antes de empujarlo a `self.hit_boxes`.
    *   En `main.rs`:
        *   Importar `desktop_search_ui::quicklook::{QuickLookClient, QuickLookCommand, WM_QUICKLOOK_STATUS}`.
        *   Unificar `copy_toast_until` en `status_toast: Option<(String, Instant)>` con `TOAST_TIMER_ID = 5` (1,600 ms para copia; 2,500 ms para avisos); añadir `QUICKLOOK_SWITCH_TIMER_ID = 6` (50 ms), `settings_scroll: f32` (actualizado con `WM_MOUSEWHEEL` cuando `settings_open == true` y reiniciado al cerrar) y `suppress_next_char: bool` + `suppress_next_syschar: bool`.
        *   Unificar la captura de atajos en `set_capturing_hotkey(Option<HotkeySlot>)` (exigiendo `alt || ctrl || shift` también para `HotkeySlot::Preview`), actualizando `WM_HOTKEY` a `rt.state.capturing_hotkey.is_none()`, bloqueando `WM_CHAR`/`WM_SYSCHAR` mientras `capturing_hotkey.is_some()` o si `suppress_next_char`/`suppress_next_syschar` están activos, y limpiando con `set_capturing_hotkey(None)` en `OverlayBackdrop`, `SettingsClose`, `MenuHeader`, `ToggleSettings`, `SettingsOpenFloating`, `ShortcutCommand::FocusAndSelectAll` y `AppState::on_global_hotkey()`.
        *   En `WM_KEYDOWN` / `WM_SYSKEYDOWN` (antes de filtrar `WM_SYSKEYDOWN`): si la combinación coincide con `config.preview_hotkey`, consumir el evento activando `suppress_next_char = true` / `suppress_next_syschar = true` y, siempre que `!(mode == WindowMode::FloatingBar && query.is_empty())` y exista ruta seleccionada:
            *   Si `mode == WindowMode::FloatingBar`, retirar temporalmente `HWND_TOPMOST` con `SetWindowPos(self.floating_hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)` (restaurando `HWND_TOPMOST` en `WM_SETFOCUS` **únicamente** cuando `hwnd == rt.floating_hwnd && rt.state.mode == WindowMode::FloatingBar`, y en **ambas** ramas `focus: true` / `focus: false` de `ShowFloatingBar`).
            *   Alternar `state.preview_session_active` y llamar `quicklook.send(QuickLookCommand::Toggle, path)`.
        *   En cambios de fila (`MoveSelection`, `PageMove`, `JumpToStart`, `JumpToEnd`, clic en `ResultRow` y `QueryResult` por scroll): si `state.preview_session_active && config.preview_follow_selection`, armar `QUICKLOOK_SWITCH_TIMER_ID` (50 ms) para enviar `QuickLookCommand::Switch`.
        *   En `WM_QUICKLOOK_STATUS` (`wparam.0 == 0`): poner `state.preview_session_active = false` y activar `status_toast` con `strings.status_quicklook_missing` (2,500 ms).
        *   Limpiar `state.preview_session_active = false` también en el cierre a bandeja (`MenuItem(0, 2)` en v1.2, migrado a `(0, 4)` en v1.4) y en `WM_CLOSE`.

*   **Checkpoint Fase v1.2:** Implementar los tests de v1.2 listados en el Item 20, ejecutar `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` y verificar RAM privada ≤ 50 MB.

---

### Fase v1.3 — Conteo de archivos en carpetas (IPC en memoria) y `folder_tree` (acordeón `depth = 1`)

#### 8. `crates/core/src/ipc.rs` (Modify)

*   **Type / Scope:** IPC protocol schema (`file-index-core`).
*   **Proposed Changes:**
    *   Añadir al final de `ClientRequest`:
        *   `FolderChildCount { req_id: u64, drive: u8, entry_idx: u32, index_gen: u64 }`
    *   Añadir al final de `ServiceEvent`:
        *   `FolderChildCountReply { req_id: u64, drive: u8, entry_idx: u32, index_gen: u64, files: u64, dirs: u64 }`

#### 9. `crates/service/src/store.rs` & `crates/service/src/pipe_server.rs` (Modify)

*   **Type / Scope:** Stable delta indices, in-memory folder child counter & IPC handler (`ntfs-index-service`).
*   **Proposed Changes:**
    *   En `store.rs`:
        *   Añadir `delta_idx: u32` a `DeltaEntry`, más `next_delta_idx: u32` y `delta_idx_to_frn: HashMap<u32, u64>` en `VolumeStore`: al crear/renombrar en `apply_usn`, si `frn` ya existe en `self.deltas`, **reutilizar su `delta_idx` existente** (evitando fugas de claves obsoletas en `delta_idx_to_frn`); en `Delete`, retirar `old.delta_idx` de `delta_idx_to_frn`; en `compact()`, reiniciar `next_delta_idx = 0` y `delta_idx_to_frn.clear()`. Reemplazar los 10 sitios `base_len.saturating_add(d_i as u32)` en `store.rs` por `base_len.saturating_add(d.delta_idx)`.
        *   Implementar `VolumeStore::count_direct_children(&self, entry_idx: u32) -> (u64, u64)` y `MultiVolumeStore::count_folder_children(&self, drive: u8, entry_idx: u32, expected_index_gen: u64) -> Option<(u64, u64)>`:
            *   Si `self.index_gen != expected_index_gen`, devolver `None` (solicitud obsoleta). Comparar `drive` de forma insensible a mayúsculas; si no existe el volumen, devolver `Some((0, 0))`.
            *   Si `entry_idx < base_len`: recorrer `entries.iter().enumerate().skip(1)` comprobando primero `entry.parent_idx == entry_idx` y luego `!self.deleted_base.contains(&(i as u32))`, acumulando `(files, dirs)`; después sumar los `deltas.values()` cuyo `self.mft_map.lookup(d.parent_frn) == Some(entry_idx)`.
            *   Si `entry_idx >= base_len`: resolver `frn` vía `delta_idx_to_frn.get(&(entry_idx - base_len))`. Si existe, sumar `deltas.values()` con `d.parent_frn == frn` **y**, si `let Some(old_base_idx) = self.mft_map.lookup(frn)` (carpeta base renombrada), sumar también las entradas activas de `entries` con `entry.parent_idx == old_base_idx`.
    *   En `pipe_server.rs`: manejar `ClientRequest::FolderChildCount` en `handle_request` invocando `count_folder_children` y devolviendo `Some(ServiceEvent::FolderChildCountReply { ... })`, o `None` (sin respuesta) si `count_folder_children` devuelve `None` por `index_gen` obsoleto.

#### 10. `crates/ui/src/pipe_client.rs` (Modify)

*   **Type / Scope:** Client IPC request coalescing (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Reemplazar la lógica de coalescencia en `pipe_client.rs:224-235` por drenaje en tres ranuras (`latest_query: Option<ClientRequest>`, `latest_folder_count: Option<ClientRequest>`, `controls: Vec<ClientRequest>`) para coalescer ráfagas mixtas de `Query` y `FolderChildCount` (*latest-wins*) sin perder mensajes de control.

#### 11. `crates/ui/src/lib.rs`, `crates/ui/src/metadata.rs` & `crates/ui/src/folder_tree.rs` (Modify / Create)

*   **Type / Scope:** Library visibility for `metadata`, shared `FILETIME` helper & on-demand depth-1 folder enumerator (`desktop-search-ui`).
*   **Proposed Changes:**
    *   En `lib.rs`: exportar `pub mod metadata;` y `pub mod folder_tree;` (actualizando `main.rs` y `renderer.rs` para importar `desktop_search_ui::metadata` en lugar de `mod metadata;` privado en el binario).
    *   En `metadata.rs`: exponer `pub fn filetime_to_local_str_and_unix(ft: FILETIME) -> (String, Option<i64>)` para reutilización directa desde `folder_tree.rs`.
    *   Crear `crates/ui/src/folder_tree.rs`:
        *   Definir `pub const MAX_INLINE_CHILDREN: usize = 200;` y `pub const WM_FOLDER_TREE_READY: u32 = WM_USER + 7;`.
        *   Definir `pub struct InlineChildRow { pub name: String, pub full_path: String, pub is_dir: bool, pub meta: FileMeta }` (con `full_path` siempre limpio sin prefijo `\\?\`, reutilizando `FileMeta` de `crate::metadata`).
        *   Definir `pub struct ExpandedFolder { pub parent_full_path: String, pub children: Vec<InlineChildRow>, pub has_more: bool, pub error_msg: Option<String>, pub selected_child: Option<usize>, pub inline_scroll: usize }`.
        *   Definir `pub enum DisplayRow<'a> { Result { row_idx: usize, row: &'a ResultRow }, InlineChild { child_idx: usize, child: &'a InlineChildRow }, InlineOverflow { parent_path: &'a str }, InlineInfo { message: &'a str } }` y `pub fn project_rows<'a>(rows: &'a [ResultRow], expanded: Option<&'a ExpandedFolder>, max_inline_visible: usize) -> Vec<DisplayRow<'a>>` (donde `renderer.rs` pasa `max_inline_visible = visible_rows.saturating_sub(parent_vis_idx + 1).clamp(1, 12)`).
        *   Implementar `FolderTreeLoader` (hilo de fondo con `tree_req_id: u64` monotónico anti-obsolescencia) que enumera con `FindFirstFileW` / `FindNextFileW` / `FindClose` usando prefijo `\\?\` (o `\\?\UNC\`), descarta `.` y `..`, corta al detectar `MAX_INLINE_CHILDREN + 1` entradas (`has_more = true`), ordena los hasta 200 hijos capturados (carpetas primero, luego archivos con `file_index_core::text::cmp_natural_folded`), captura `ERROR_ACCESS_DENIED` en `error_msg` y notifica `WM_FOLDER_TREE_READY`.

#### 12. `crates/ui/src/shortcuts.rs`, `crates/ui/src/state.rs`, `crates/ui/src/i18n.rs`, `crates/ui/src/renderer.rs` & `crates/ui/src/main.rs` (Modify)

*   **Type / Scope:** `KeyEvent::alt`, folder count rendering, `folder_tree` UI & keyboard wiring (`desktop-search-ui`).
*   **Proposed Changes:**
    *   En `shortcuts.rs`: añadir `pub alt: bool` a `KeyEvent`, exigir `alt == false` en todas las ramas existentes, añadir `ShortcutCommand::ExpandFolder` (`Alt+→`) y `ShortcutCommand::CollapseFolder` (`Alt+←`), y actualizar los literales `KeyEvent` existentes en `main.rs` y `crates/ui/tests/ui_state_tests.rs`.
    *   En `state.rs`:
        *   Añadir `pub folder_count_req_id: u64`, `pub folder_counts: HashMap<(u8, u32), (u64, u64)>` (máximo 64 entradas; se vacía al cambiar `index_gen` o al alcanzar 64 entradas antes de insertar) y `pub expanded_folder: Option<ExpandedFolder>`.
        *   Añadir `pub fn clear_view_overlays(&mut self)` (limpia `expanded_folder` y estado de selección temporal) y helper `pub fn selected_active_path(&self) -> Option<String>` que devuelve la ruta de `selected_child` si hay un hijo inline seleccionado, o `selected_full_path()` en caso contrario.
    *   En `i18n.rs`: añadir literales exactos `ES` / `EN`:
        *   `folder_empty`: `"Vacía"` / `"Empty"`
        *   `folder_file_singular`: `"archivo"` / `"file"`
        *   `folder_files_plural`: `"archivos"` / `"files"`
        *   `folder_sub_singular`: `"carpeta"` / `"folder"`
        *   `folder_subs_plural`: `"carpetas"` / `"folders"`
        *   `folder_more_in_explorer`: `"+ más — Abrir en Explorador"` / `"+ more — Open in Explorer"`
        *   `folder_access_denied`: `"Sin permiso de lectura"` / `"Access denied"`
    *   En `renderer.rs`:
        *   Formatear el conteo de carpeta con helper puro `format_folder_count(files, dirs, strings)` en la `Info bar` de `MainWindow` y en la zona izquierda del pie de `FloatingBar` (con truncado determinista por elipsis) **únicamente** cuando el elemento seleccionado es carpeta (`ResultRow.is_dir` con `selected_child.is_none()`). Cuando `expanded_folder.selected_child == Some(c)`, la `Info bar` muestra directamente los metadatos (`name`, `meta.size_bytes`, `meta.modified`, `full_path`) de `InlineChildRow` (sin `FolderChildCount`).
        *   En `TableColumn::Name` de `MainWindow`: reservar un canal uniforme de `16 px` a la izquierda en **todas** las filas para mantener alineados iconos de archivo y carpeta (chevron `14×14` en carpetas dibujado con líneas Direct2D en `col_x + 4.0`, icono en `col_x + 20.0`, texto en `col_x + 42.0`), empujando `HitTarget::FolderExpandToggle(i)` **después** de `HitTarget::ResultRow(i)`.
        *   Renderizar `DisplayRow::InlineChild` con sangría `+22 px`, línea guía vertical 1 px (`t.divider`), `HitTarget::InlineChildRow(child_idx)` y `HitTarget::InlineOverflowRow`; mientras `expanded_folder.is_some()`, sustituir el relleno deslizante `anim_sel_row` por relleno estático en el `DisplayRow` activo para evitar desfasamiento vertical.
    *   En `main.rs`:
        *   Reenviar `WM_SYSKEYDOWN` a `resolve_shortcut` pasando `alt`; si `resolve_shortcut` devuelve `Some(cmd)`, marcar `handled = true` y `suppress_next_syschar = true`; si devuelve `None`, dejar pasar a `DefWindowProcW` para no romper `Alt+F4` ni `Alt+Espacio`.
        *   Añadir `FOLDER_COUNT_TIMER_ID = 7` (100 ms) disparado al seleccionar una carpeta no cacheada (por teclado, ratón o al recibir `QueryResult` con fila 0 carpeta) y procesar `ServiceEvent::FolderChildCountReply` en `handle_pipe_messages` (validando `index_gen == state.index_gen`, vaciando si `len() >= 64`, insertando y llamando `invalidate()`).
        *   Limpiar `folder_counts` en `StatusReply` e `IndexChanged` cuando cambie `index_gen`; llamar `clear_view_overlays()` en `set_filter`, `MenuItem(2, 9)` y `toggle_sort`.
        *   Reglas exactas de teclado y rueda con `expanded_folder.is_some()`: `↓` desde el padre expandido entra en `selected_child = Some(0)` (si hay hijos); `↓` en el último hijo avanza al siguiente `ResultRow` (`selected_child = None`, manteniendo o colapsando si sale de pantalla); `↑` en `selected_child == Some(0)` vuelve al padre (`selected_child = None`); `PageUp`/`PageDown`/`Home`/`End` colapsan `expanded_folder`; `WM_MOUSEWHEEL` sobre filas `InlineChild` desplaza `inline_scroll` dentro de `0..=max_inline_scroll`, y fuera desplaza `state.scroll_offset` (colapsando `expanded_folder` si el padre sale de `state.rows`).
        *   Conectar `ExpandFolder`/`CollapseFolder`, `HitTarget::FolderExpandToggle`, `WM_FOLDER_TREE_READY`, clic simple/doble clic/`Enter` y `WM_RBUTTONUP` en `HitTarget::InlineChildRow(child_idx)`, `Ctrl+Enter`/`Ctrl+Shift+C`/QuickLook sobre `selected_active_path()`, y clic en `InlineOverflowRow` (`shell_win32::open_file` sobre `parent_full_path`).

*   **Checkpoint Fase v1.3:** Implementar los tests de v1.3 listados en el Item 20, ejecutar `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` y verificar RAM privada ≤ 50 MB.

---

### Fase v1.4 — Selección múltiple, *Drag & Drop*, historial, resaltado en `Ubicación`, exportación directa y publicación

#### 13. `crates/ui/Cargo.toml` & `crates/core/src/ipc.rs` (Modify)

*   **Type / Scope:** Win32 OLE features (`desktop-search-ui`) & export IPC (`file-index-core`).
*   **Proposed Changes:**
    *   En `crates/ui/Cargo.toml`: añadir `"Win32_System_Ole"`, `"Win32_System_SystemServices"`, `"Win32_System_SystemInformation"` (para `GetLocalTime`) y `"implement"` en `windows`.
    *   En `crates/core/src/ipc.rs`: añadir al final de `ClientRequest` / `ServiceEvent`:
        *   `ClientRequest::ExportQuery { text: String, filter: FilterKind, omit_patterns: Vec<String>, max_rows: u32 }`
        *   `ServiceEvent::ExportChunk { rows: Vec<ResultRow>, done: bool }`

#### 14. `crates/service/src/pipe_server.rs`, `crates/service/src/store.rs` & `crates/service/src/main.rs` (Modify)

*   **Type / Scope:** Per-connection `active_gen`, race-free single-pass streaming export & uninstall history purge (`ntfs-index-service`).
*   **Proposed Changes:**
    *   En `pipe_server.rs`:
        *   Mover `active_gen: AtomicU64` a variable local por conexión dentro de `handle_client` (pasándola a `handle_request`) para aislar completamente la UI de conexiones de exportación.
        *   Cambiar `ServerContext::clients` a `Mutex<Vec<(u64, mpsc::Sender<ServiceEvent>)>>` con `next_client_id: AtomicU64` para asignar un `client_id` único en `handle_client` y retirar explícitamente el clon con `clients.retain(|(id, _)| *id != client_id)` tanto al cerrar la conexión como antes de exportar.
        *   Interceptar `ClientRequest::ExportQuery` en `handle_client` **antes** de `handle_request` (dejando `handle_request` devolviendo `None` para `ExportQuery`): retirar `client_id` de `ctx.clients`, soltar `tx` local y unir `writer_thread.join()` (al no quedar clones de `Sender`, `rx.recv()` termina al instante sin bloqueo ni carreras con *broadcasts*), transmitir tramas `ServiceEvent::ExportChunk` directamente con `write_all_overlapped` (garantizando siempre una trama terminal `ExportChunk { rows: vec![], done: true }` incluso con 0 resultados), abortar si falla la escritura y cerrar la conexión al terminar.
    *   En `store.rs`: implementar `MultiVolumeStore::export_query(...)` que ejecuta **una sola pasada en orden determinista de volumen/índice** (respetando unidad requerida, `path_clauses`, `omit_patterns` y tope `max_rows.min(100_000)`, sin buffering de ordenamiento global en RAM), invocando un callback por lotes acotados a `≤ 512 KB` estimados (máximo 512 filas por lote para no exceder nunca `MAX_FRAME_BYTES = 1 MiB`).
    *   En `crates/service/src/main.rs`: en `cmd_uninstall(purge_config)`, eliminar también `%AppData%\NtfsFileSearch\history.txt` junto con `config.toml`.

#### 15. `crates/ui/src/dnd.rs` (Create)

*   **Type / Scope:** Outbound Win32 OLE Drag & Drop (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Implementar `#[implement(IDropSource)] struct SimpleDropSource`:
        *   `QueryContinueDrag(&self, fescapepressed: BOOL, grfkeystate: MODIFIERKEYS_FLAGS) -> HRESULT`: devuelve `DRAGDROP_S_CANCEL` si `fescapepressed.as_bool()` o `(grfkeystate & MK_RBUTTON).0 != 0`, `DRAGDROP_S_DROP` si `(grfkeystate & MK_LBUTTON).0 == 0`, o `S_OK`.
        *   `GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT`: devuelve `DRAGDROP_S_USEDEFAULTCURSORS`.
    *   Implementar `pub fn start_file_drag(paths: &[String]) -> Result<(), String>`:
        *   Resolver PIDLs absolutos con `ILCreateFromPathW` (omitiendo nulos si alguna ruta ya no existe y garantizando `ILFree` vía guardia RAII).
        *   Construir el `IShellItemArray` con `SHCreateShellItemArrayFromIDLists(&pidls)` y enlazar `IDataObject` mediante `BindToHandler(None, &BHID_DataObject)` (soporte nativo multi-carpeta y multi-volumen para `CF_HDROP` y `CFSTR_SHELLIDLIST`).
        *   Invocar `let mut effect = DROPEFFECT(0); DoDragDrop(&data_obj, &drop_source, DROPEFFECT_COPY | DROPEFFECT_LINK, &mut effect)` (4 parámetros; devuelve `HRESULT`).

#### 16. `crates/ui/src/export.rs` (Create) & `crates/ui/src/lib.rs` (Modify)

*   **Type / Scope:** Streaming direct-to-Downloads TXT/CSV exporter (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Exportar `pub mod export;` en `crates/ui/src/lib.rs`.
    *   En `export.rs`:
        *   Definir `pub enum ExportFormat { Txt, Csv }`, `pub const MAX_EXPORT_ROWS: u32 = 100_000;` y `pub const WM_EXPORT_DONE: u32 = WM_USER + 8;`.
        *   Implementar `pub fn default_export_path(format: ExportFormat) -> PathBuf` usando `windows::Win32::System::SystemInformation::GetLocalTime` (`Win32_System_SystemInformation`, sin nuevos crates) para `%USERPROFILE%\Downloads\JustFind_YYYYMMDD_HHMMSS.{csv|txt}` (fallback `%USERPROFILE%`).
        *   Implementar `pub fn csv_escape(field: &str) -> String` (RFC 4180), `pub fn write_rows_txt<W: Write>(writer: &mut W, rows: &[ResultRow]) -> io::Result<()>` (una ruta absoluta por línea terminada en `\r\n`) y `pub fn write_rows_csv<W: Write>(writer: &mut W, rows: &[ResultRow], write_header: bool, is_es: bool) -> io::Result<()>` (emitiendo BOM UTF-8 `\u{FEFF}` cuando `write_header == true`, saltos `\r\n`, `Tipo` vía `file_type_badge(&row.name, row.is_dir)`, `Ubicacion` = `row.parent_path` crudo y columnas `Nombre,Ubicacion,Tipo,RutaCompleta` / `Name,Location,Type,FullPath`).
        *   Implementar `pub fn spawn_export_job(...)`: abre conexión síncrona dedicada a `file_index_core::ipc::PIPE_NAME` con `std::fs::OpenOptions::new().read(true).write(true).open(PIPE_NAME)` (reintentando con `WaitNamedPipeW` ante `ERROR_PIPE_BUSY`), envía `ClientRequest::ExportQuery` con el *snapshot* de consulta, filtro y omisiones, lee `ServiceEvent::ExportChunk` con `read_frame` hasta `done == true` (abortando en `ServiceEvent::Error`), escribe en *streaming* con `BufWriter`, guarda `Result<(PathBuf, usize), String>` en un `Arc<Mutex<Option<...>>>` y publica `WM_EXPORT_DONE`.

#### 17. `crates/ui/src/config.rs` & `crates/ui/src/format_helpers.rs` (Modify)

*   **Type / Scope:** Separate `history.txt` persistence & `Query::parse`-backed location highlight (`desktop-search-ui`).
*   **Proposed Changes:**
    *   En `config.rs`: añadir `pub struct QueryHistory { pub entries: Vec<String> }` con `default_path()` en `%AppData%\NtfsFileSearch\history.txt`, `load_from` (ignora líneas vacías y trunca a `MAX_RECENT_QUERIES = 25`), `save_to` (escritura atómica temp+rename, 1 consulta por línea), `push(query)` (reemplaza `\r`/`\n` por espacio, recorta espacios, ignora vacíos, deduplica insensible a mayúsculas colocando la más reciente en índice `0`, tope `25`), `remove(idx)` y `clear()`.
    *   En `format_helpers.rs`: añadir `pub fn find_path_match_ranges(display_path: &str, query: &str) -> Vec<(usize, usize)>` recorriendo `parsed.clauses` de `file_index_core::query::Query::parse(query, FilterKind::All)` sobre términos positivos (`!term.negated`) de tipo `TermKind::Path { pattern, case_sensitive, .. }` y `TermKind::Drive(d)`, eliminando comodines `*`/`?`, respetando `case_sensitive` y emparejando segmentos visibles cuando `short_parent_path` elide segmentos intermedios con `…`, reutilizando el buscador UTF-8 plegado de `find_query_match_ranges`.

#### 18. `crates/ui/src/shortcuts.rs`, `crates/ui/src/state.rs`, `crates/ui/src/i18n.rs`, `crates/ui/src/renderer.rs` & `crates/ui/src/main.rs` (Modify)

*   **Type / Scope:** Multi-select (`BTreeSet<String>`), `QueryHistory` in `AppState`, location highlights, lazy OLE DnD & export wiring (`desktop-search-ui`).
*   **Proposed Changes:**
    *   En `shortcuts.rs`: añadir `ShortcutCommand::ExtendSelection(isize)` (`Shift+↑/↓`, `alt: false`), `ShortcutCommand::SelectAllRows` (`Ctrl+Shift+A`, `alt: false`) y `ShortcutCommand::OpenHistory` (`Alt+↓`, `alt: true`).
    *   En `state.rs`:
        *   Almacenar `pub history: QueryHistory` directamente en `AppState` (evitando cambiar las firmas de `sync_floating_height()` y `Renderer`), junto con `pub selected_paths: BTreeSet<String>` (tope `MAX_MULTI_SELECT = 500`), `pub row_selection_anchor: Option<usize>`, `pub history_open: bool`, `pub history_index: usize` y `pub history_scroll: usize`.
        *   Implementar `select_single_path(path, row_idx)`, `toggle_select_path(path, row_idx)` (si `selected_paths` está vacío, siembra primero `selected_active_path()` antes de alternar), `select_range_rows(target_idx)`, `select_all_loaded_rows()` y `active_selected_paths() -> Vec<String>` (con fallback a `selected_active_path()` si `selected_paths` está vacío). Limpiar `selected_paths` en cambio de consulta/filtro/orden (no en scroll) y en `MoveSelection` simple (actualizando `row_selection_anchor = Some(selected_row)`).
        *   Definir precedencia completa de `on_escape`: `capturing_hotkey` → `settings_open` → `info_menu_open` → `open_menu` → `history_open` → `selection_range()` → `selected_paths.len() > 1` / `expanded_folder` → ocultar `FloatingBar`. Resetear `history_open = false` en `on_focus_lost` y `on_global_hotkey`; incluir `history_open` en `anim_overlay_alpha`, `floating_phase()` y `sync_floating_height()` (`FLOATING_HEADER_H + 24.0 + history.entries.len().min(8) as f32 * 30.0 + 28.0` cuando `history_open && !history.entries.is_empty()`).
    *   En `i18n.rs`: añadir literales exactos `ES` / `EN`:
        *   `item_export_csv`: `"Exportar a CSV"` / `"Export to CSV"`
        *   `item_export_txt`: `"Exportar a TXT"` / `"Export to TXT"`
        *   `export_done_suffix`: `"resultados exportados en Descargas"` / `"results exported to Downloads"`
        *   `export_failed`: `"Error al exportar resultados"` / `"Failed to export results"`
        *   `export_busy`: `"Exportación en curso…"` / `"Export already in progress…"`
        *   `export_empty`: `"Sin resultados para exportar"` / `"No results to export"`
        *   `info_multi_selected_suffix`: `"elementos seleccionados"` / `"items selected"`
        *   `history_header`: `"Búsquedas recientes"` / `"Recent searches"`
        *   `history_clear`: `"Limpiar historial"` / `"Clear history"`
    *   En `renderer.rs`:
        *   Resaltar toda fila (`ResultRow` o `InlineChildRow`) cuya ruta pertenezca a `state.selected_paths`; cuando `selected_paths.len() > 1`, omitir el relleno `anim_sel_row` para evitar doble opacidad y mostrar `format!("{} {}", state.selected_paths.len(), strings.info_multi_selected_suffix)` en la `Info bar`.
        *   En `TableColumn::Location`: dibujar píldoras de coincidencia con `find_path_match_ranges(&loc_text, &state.query)`.
        *   Fijar los índices exactos del menú **Archivo**: `(0, 0)` Abrir, `(0, 1)` Reescanear, `(0, 2)` Exportar a CSV, `(0, 3)` Exportar a TXT, `(0, 4)` Cerrar a la bandeja, `(0, 5)` Salir.
        *   Renderizar el desplegable del historial (hasta 8 filas visibles con scroll sobre `state.history.entries`, `HitTarget::HistoryItem(usize)`, `HitTarget::HistoryDelete(usize)` y `HitTarget::HistoryClear`) tanto en `MainWindow` como dentro de `draw_floating_contents` en `FloatingBar`.
    *   En `main.rs`:
        *   Declarar `mod dnd;` en `main.rs`; mantener `CoInitializeEx` en arranque y añadir `ole_initialized: bool` en `UiRuntime` (llamando `OleInitialize(None)` perezosamente en el primer arrastre y, al salir, leer `let was_ole = RUNTIME.with(|c| c.borrow_mut().take().is_some_and(|rt| rt.ole_initialized));` antes de ejecutar `if was_ole { OleUninitialize(); }`).
        *   Cambiar `WM_LBUTTONDOWN` y `WM_LBUTTONDBLCLK` de `cell.borrow_mut()` a `cell.try_borrow_mut()` para evitar pánicos por reentrancia modal, pasando coordenadas físicas `(px, py)` y `(ctrl, shift)` a `handle_click`.
        *   Gestionar `Ctrl+Clic`, `Shift+Clic`, `ExtendSelection` y `SelectAllRows` (acotados a `WindowMode::MainWindow`, colapsando `expanded_folder` si está abierto), diferir colapso de multi-selección a `WM_LBUTTONUP` si no hubo arrastre, comparar `drag_pending` en **píxeles físicos** contra `SM_CXDRAG`/`SM_CYDRAG` e invocar `dnd::start_file_drag(&paths)` fuera del préstamo `RUNTIME` con `ReleaseCapture()` y `suppress_focus_loss = true`; copiar `active_selected_paths()` en `Ctrl+Shift+C` y `Ctrl+C` (sin texto seleccionado); usar `selected_active_path()` en `InfoBarName`/`InfoBarLocation`; en `WM_RBUTTONUP`, preservar multi-selección si la fila ya está seleccionada.
        *   Cargar `state.history` desde `QueryHistory::default_path()` al arrancar; abrir historial con `OpenHistory` (`Alt+↓`) o `↓` en `FloatingBar` compacto (no-op si está vacío); manejar `↑`/`↓`/`Enter`/`Del`/`Esc` y cerrar `history_open = false` en `WM_CHAR` insertando el carácter; registrar consultas tras abrir archivo, revelar, pulsar `Enter` o transferir a `MainWindow`.
        *   Migrar los manejadores de **Archivo**: `(0, 2)` Exportar a CSV y `(0, 3)` Exportar a TXT (mostrando aviso `export_busy` / `status_disconnected` / `export_empty` si no aplica; aviso `format!("{count} {}", strings.export_done_suffix)` en `WM_EXPORT_DONE`), desplazando el manejador existente de Cerrar a bandeja (con `state.preview_session_active = false`) a `(0, 4)` y Salir a `(0, 5)`.

#### 19. `LICENSE-MIT`, `LICENSE-APACHE`, `THIRD_PARTY_LICENSES` (Create), `Cargo.toml`, `crates/{core,service,ui,installer}/Cargo.toml`, `scripts/build-installer.ps1`, `README.md` (Modify)

*   **Type / Scope:** Dual licensing, third-party notices, release checksums & docs (repo root).
*   **Proposed Changes:**
    *   Crear `LICENSE-MIT`, `LICENSE-APACHE` (copyright `Noukah`, 2026) y `THIRD_PARTY_LICENSES` (aviso SIL OFL 1.1 de `Figtree` e iconos SVG).
    *   Añadir `license = "MIT OR Apache-2.0"` en `[workspace.package]` de `Cargo.toml`, `license.workspace = true` en `crates/core/Cargo.toml`, `crates/service/Cargo.toml` y `crates/ui/Cargo.toml`, y `license = "MIT OR Apache-2.0"` en `crates/installer/Cargo.toml` (excluido del workspace).
    *   En `scripts/build-installer.ps1`: calcular `(Get-FileHash $out -Algorithm SHA256).Hash.ToLowerInvariant()` y escribir `dist\FileSearch-Setup.exe.sha256` en UTF-8 sin BOM (`[System.IO.File]::WriteAllText`).
    *   En `README.md`: reemplazar el `[TODO]` de licencia por enlaces a `LICENSE-MIT` y `LICENSE-APACHE`, y actualizar la tabla de funciones con v1.2–v1.4 al concluir la implementación.

#### 20. `crates/core/tests/index_and_query_tests.rs`, `crates/service/tests/ipc_and_store_tests.rs`, `crates/ui/tests/ui_state_tests.rs` (Modify)

*   **Type / Scope:** Automated unit & integration tests across all 3 crates.
*   **Proposed Changes:**
    *   `crates/core/tests/index_and_query_tests.rs`: *roundtrip* IPC mediante `write_frame` / `read_frame` de `FolderChildCount`, `FolderChildCountReply`, `ExportQuery` y `ExportChunk`.
    *   `crates/service/tests/ipc_and_store_tests.rs`: pruebas de `MultiVolumeStore::count_folder_children` (carpeta base con archivos/subcarpetas, exclusión de `deleted_base`, deltas nuevos, **carpeta base renombrada en `deltas`**, rechazo por `index_gen` obsoleto) y prueba de `export_query` + `active_gen` por conexión (exportación concurrente sin cancelar búsquedas de otro cliente).
    *   `crates/ui/tests/ui_state_tests.rs`:
        *   `quicklook::{format_pipe_name, format_pipe_message}`, *roundtrip* de `preview_hotkey` y `preview_follow_selection` (verificando default `true` al cargar config v1.1 sin el campo) y reinicio de `preview_session_active` en `WindowMode::Hidden`.
        *   `folder_tree::project_rows` (acordeón, `has_more`, `selected_child`, `inline_scroll`, cierre al cambiar consulta) y `folder_counts` (tope 64 entradas + invalidación por `index_gen`).
        *   `AppState` multi-selección (`selected_paths` sobrevive a scroll, `toggle_select_path`, `select_range_rows`, `select_all_loaded_rows`, `ExtendSelection`/`SelectAllRows` en `shortcuts.rs`), `QueryHistory` (deduplicación, tope 25, `clear`, *roundtrip* en `history.txt`, prioridad de `Escape` en `FloatingBar`), `find_path_match_ranges` (con acentos, comillas `"C:\Program Files"`, `!path:` y `C:`) y `export::{csv_escape, write_rows_txt, write_rows_csv}` (BOM UTF-8, comas, comillas dobles y saltos de línea).

*   **Checkpoint Fase v1.4:** `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, compilación `--release`, generación del instalador + `.sha256` y verificación de RAM privada ≤ 50 MB.

---

### Verification Plan

*   **Análisis estático y linting:** `cargo clippy --workspace --all-targets -- -D warnings` (0 errores, 0 advertencias).
*   **Pruebas unitarias e integración:** `cargo test --workspace` (100 % aprobadas en `file-index-core`, `ntfs-index-service` y `desktop-search-ui`).
*   **Compilación y empaquetado:** `cargo build --workspace --release` y `powershell -ExecutionPolicy Bypass -File .\scripts\build-installer.ps1` (empaquetado con el crate nativo `crates\installer`, sin requerir Inno Setup), verificando `dist\FileSearch-Setup.exe` y `dist\FileSearch-Setup.exe.sha256`.
*   **Verificación manual y presupuesto de RAM (en equipo con `C:` + `D:`, ~2M entradas, al cerrar cada fase):**
    *   **RAM privada en reposo:** `Get-Process ntfs-index-service, desktop-search-ui | Select-Object Name, @{N='Privada_MB';E={[math]::Round($_.PrivateMemorySize64/1MB,2)}}` confirmando suma **≤ 50 MB** (incluyendo después de exportar CSV/TXT).
    *   **v1.2 QuickLook:** con QuickLook abierto, probar `Ctrl+Espacio` desde `MainWindow` y `FloatingBar` expandida (confirmar que `FloatingBar` cede `TOPMOST` y permanece visible); probar `↑`/`↓` en modo seguimiento y verificar el aviso no bloqueante al cerrar QuickLook.
    *   **v1.3 Carpetas:** seleccionar carpetas vacías, renombradas y grandes (p. ej. `C:\Windows\System32`) con flechas y ratón confirmando conteo exacto en `Info bar` y pie de `FloatingBar` sin bloquear el hilo de UI; expandir/colapsar con chevron y `Alt+→`/`Alt+←` en `MainWindow` verificando acordeón, navegación por hijos y tope de 200 hijos (`+ más`).
    *   **v1.4 Productividad:** seleccionar múltiples archivos (`Ctrl+Clic`, `Shift+Clic`, `Shift+↑/↓`, `Ctrl+Shift+A`), arrastrarlos a una carpeta del Explorador y a Discord (verificando copia segura sin mover); probar `Alt+↓` en `MainWindow` y `↓` en `FloatingBar` compacto para historial y `Limpiar historial`; buscar `"C:\Program Files"` o `docs/contrato` verificando resaltado en `Ubicación`; y exportar a `.csv` y `.txt` comprobando acentos UTF-8 (BOM) y separación de columnas RFC 4180 en Excel y Bloc de notas.

--------------------------------------------------------------------------------

*Drafted and resolved with EGM*
