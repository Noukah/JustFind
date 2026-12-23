# JustFind v1.1: Consolidación del Buscador de Archivos, Rutas Multivolumen y Animaciones a Tasa Nativa

*   **Author:** Noukah
*   **Status:** Proposed
*   **Date:** 2026-12-22

--------------------------------------------------------------------------------

## Overview

JustFind v1 es un buscador local de archivos para Windows 10/11 (`x86_64`) compuesto por tres crates en Rust: `file-index-core` (motor de consultas y ranking), `ntfs-index-service` (servicio de Windows con privilegios `LocalSystem` que lee volúmenes NTFS mediante `FSCTL_ENUM_USN_DATA` y el diario `USN Journal`, persistiendo un índice por volumen en archivos mapeados en memoria `mmap`) y `desktop-search-ui` (interfaz sin privilegios en Win32 + Direct2D + DirectWrite con dos vistas: `MainWindow` y la barra flotante `FloatingBar`). En el equipo objetivo (~2.09M de entradas en `C:` y `D:`, ventana abierta en reposo), el presupuesto base combinado se mantiene dentro de un objetivo de **≤ 50 MB de RAM privada** (*Private Working Set* / `PrivateMemorySize64`, excluyendo páginas respaldadas por archivos `mmap`).

Este diseño consolida el buscador de archivos v1.1 corrigiendo errores de cobertura multivolumen, habilitando búsqueda por unidad y ruta, sincronizando las animaciones a la tasa de refresco nativa del monitor (60–240 Hz) sin añadir otro backend gráfico, y refinando el flujo entre `FloatingBar`, `MainWindow` y la `Info bar` (barra de estado inferior de `MainWindow`). Las capacidades de UI más complejas —previsualización externa (`PreviewWindow`, v1.2), expansión inline de carpetas (`folder_tree`, v1.3) y módulos fuera de búsqueda de archivos— quedan desacopladas en `## Future Improvements` para mantener v1.1 acotado, verificable y dentro del presupuesto de memoria.

## The Problem

1.  **Cobertura multivolumen y exclusión NTFS incorrectas:**
    *   `Query::parse` en [`query.rs`](../../crates/core/src/query.rs) evalúa únicamente nombres de archivo (`name`), sin soporte para filtros por unidad (`C:`, `D:`) ni rutas con separadores (`\`, `/`). Escribir `C:` devuelve 0 resultados porque `:` no aparece en nombres NTFS.
    *   `is_internal_ntfs_metadata` en [`ntfs_parse.rs`](../../crates/service/src/ntfs_parse.rs) descarta cualquier entrada cuyo nombre empiece con `$`, omitiendo entradas reales fuera de los metadatos internos de NTFS (como `$Recycle.Bin` o archivos de usuario/app con prefijo `$`). Sin embargo, retirar `name.starts_with('$')` sin excluir también los descendientes del registro interno `$Extend` (registro MFT `11`) dejaría pasar `$UsnJrnl`, `$ObjId`, `$Quota`, `$Reparse`, `$RmMetadata` y `$TxfLog` (que tienen números de registro `>= 24`), provocando que `VolumeStore::build_from_items` los reubique bajo `C:\`.
    *   En [`crates/service/src/main.rs`](../../crates/service/src/main.rs) y [`store.rs`](../../crates/service/src/store.rs), `force_rescan` (`AtomicBool`) y `MultiVolumeStore::scanning` (`bool`) son banderas únicas compartidas entre todos los volúmenes NTFS: un reescaneo solo alcanza al primer volumen que consume la bandera; `READ_USN_JOURNAL_DATA_V0.Timeout` en [`ntfs.rs`](../../crates/service/src/ntfs.rs) recibe `500` segundos en lugar de milisegundos, retrasando el despertar de volúmenes inactivos; y en [`crates/ui/src/main.rs`](../../crates/ui/src/main.rs), `ServiceEvent::ScanProgress` apaga `state.scanning` al primer volumen en terminar o fallar (`percent == 100`).
2.  **Animaciones limitadas a ~64 Hz en monitores de alta frecuencia:**
    *   `FloatingBar` y `MainWindow` animan con `SetTimer(..., 10)` (~64 Hz por cuantización del reloj de 15.625 ms de Windows), impidiendo aprovechar monitores de 120, 144, 165 o 240 Hz aunque `dwmapi.dll` (`DwmFlush`) ya esté enlazado.
3.  **Omisión de rutas solicitadas explícitamente y fricción de flujo compacto → normal:**
    *   Los patrones reversibles de omisión en vista (`omission_patterns` en [`config.rs`](../../crates/ui/src/config.rs), como `\$Recycle.Bin`) continúan ocultando resultados incluso cuando el usuario escribe explícitamente esa ruta en la consulta.
    *   No existe un atajo de teclado en `FloatingBar` para transferir la búsqueda activa a `MainWindow` recargando la página completa de 64 filas, y la `Info bar` de `MainWindow` no muestra un indicador visible de la unidad o filtro activo.

## Goals

*   **Presupuesto base objetivo (≤ 50 MB de RAM privada sobre 1–2M de entradas):** Mantener `ntfs-index-service.exe` + `desktop-search-ui.exe` en **≤ 50 MB** de `PrivateMemorySize64` combinado, sin cargar librerías gráficas nuevas ni procesos adicionales.
*   **Sincronización multivolumen y filtro `$Extend`:** Conservar `FSCTL_ENUM_USN_DATA` (una entrada por `FRN` —*File Reference Number* de 64 bits que combina un número de registro MFT de 48 bits y un número de secuencia de 16 bits— para evitar duplicación de hardlinks en `WinSxS`), coordinar reescaneos y estado de escaneo de forma independiente en todos los volúmenes (`rescan_epoch`, `active_scans`, despertar en `≤ 1 s` y seguimiento por unidad en UI), y excluir únicamente registros MFT `0..=15` (excepto la raíz `5`) junto con todo el subárbol de `$Extend` (registro `11`).
*   **Búsqueda por unidad y ruta dentro de la gramática existente:** Soportar unidad (`C:`, `D:`), rutas absolutas o relativas (`C:\Windows\System32`, `docs/contrato`, `"C:\Program Files"`), prefijo `path:`, disyunción `|` y negación `!` dentro de `OrClause`, filtrando volúmenes no coincidentes antes de escanear, acelerando consultas solo de ruta con caché transitoria por directorio, omitiendo la penalización `NOISY_MARKERS` y los `omission_patterns` coincidentes ante rutas explícitas, y alineando el ranking y el resaltado visual.
*   **Animaciones a tasa nativa del monitor (60–240 Hz) con ~0 MB de RAM extra:** Reemplazar `SetTimer(..., 10)` por un sincronizador `DwmFlush()` dormido en `Condvar` (`< 0.1 %` CPU en reposo) sobre el renderizador actual, con fallback automático a `SetTimer(16)` si DWM no está disponible.
*   **Transferencia `FloatingBar` → `MainWindow` e `Info bar` informativa:** Habilitar `Ctrl+Shift+Enter` en `FloatingBar` vía `shortcuts.rs` reutilizando `AppState::on_open_main_window()` con recarga no destructiva de 64 filas, y mostrar la unidad/filtro activo en la `Info bar` de `MainWindow`.

## Non-Goals

*   **Backend dual GPU / DirectComposition (`D3D11`/`DXGI`/`DirectComposition`):** No se añade un segundo pipeline de composición ni un tercer `HWND` mientras `DwmFlush()` sobre el renderizador actual cubra la fluidez nativa sin incrementar la RAM.
*   **Previsualización externa (`PreviewWindow`, v1.2) y árbol inline de carpetas (`folder_tree`, v1.3):** Quedan desacoplados en `## Future Improvements` para diseñarse e implementarse en especificaciones independientes.
*   **Coalescencia stateful de lotes USN (`coalesce_usn_batch`):** No se introduce lógica de compactación intra-lote mientras el loteo de 500 registros, la cancelación de deltas al eliminar y el debounce de 350 ms en UI sean suficientes.
*   **Funciones fuera de búsqueda de archivos (futura v2):** Lanzador de aplicaciones/ajustes, calculadora inline (`=`), comandos del sistema (`>`), cambiador de ventanas (`@`) e historial *frecency*.
*   **Lectura cruda de la `$MFT` para expandir hardlinks:** Se mantiene `FSCTL_ENUM_USN_DATA`.
*   **Motores web embebidos:** Sin WebView2, Chromium ni Electron.
*   **Búsqueda de contenido interno (full-text search)** ni soporte de otros sistemas operativos en esta iteración.

## Open Questions

*   Ninguna pregunta abierta para el alcance v1.1.

## Critical User Journeys (CUJs)

### CUJ 1: Búsqueda acotada por unidad y ruta (`C:` / `D:`)

*   **Given:** `ntfs-index-service` ha indexado los volúmenes NTFS fijos `C:` y `D:` con estado de escaneo y reescaneo independiente por volumen.
*   **When:** El usuario escribe `C:\Windows\System32 notepad`, `D: facturas/2026 .pdf`, `C: | D: informe` o `C:\$Recycle.Bin` en `FloatingBar` o `MainWindow`.
*   **Then:** El servicio descarta volúmenes no coincidentes antes de escanear, evalúa las cláusulas de ruta sin filtrar por el último segmento como si fuera nombre de archivo, devuelve resultados de la unidad/ruta solicitada (incluyendo `$Recycle.Bin` cuando se solicita explícitamente) y resalta en UI únicamente los términos de nombre.

### CUJ 2: Reescaneo multivolumen sin pérdida de cobertura ni progreso prematuro

*   **Given:** `C:` y `D:` están montados y `D:` no recibe escrituras recientes mientras el usuario solicita `Reescanear índice`.
*   **When:** El usuario dispara un reescaneo desde `MainWindow`.
*   **Then:** Ambos volúmenes despiertan en `≤ 1 s`, ejecutan su reescaneo de forma independiente, y el indicador de escaneo en `MainWindow` permanece activo hasta que **todos** los volúmenes completen `ScanProgress` al `100 %`.

### CUJ 3: Animación sincronizada a la tasa de refresco nativa del monitor

*   **Given:** El usuario ejecuta JustFind en un monitor de 60, 120, 144, 165 o 240 Hz.
*   **When:** El usuario abre `FloatingBar` con su atajo global o cambia la altura al escribir resultados.
*   **Then:** Las animaciones avanzan al ritmo real de `DwmFlush()` sin cargar DLLs GPU adicionales ni consumir CPU en reposo; si DWM no está disponible (p. ej. sesión RDP básica), el sincronizador cae de forma transparente a `SetTimer(16)`.

### CUJ 4: Transferencia `FloatingBar` → `MainWindow` e `Info bar` con contexto activo

*   **Given:** El usuario busca `C: .pdf` en `FloatingBar` (donde se muestran hasta 9 resultados) y selecciona la fila 4.
*   **When:** El usuario pulsa `Ctrl+Shift+Enter` en `FloatingBar`.
*   **Then:** Se abre `MainWindow` conservando `query`, `filter`, `scroll_offset` y `selected_row`, recargando la vista completa de 64 filas, y la `Info bar` muestra el indicador de unidad/filtro activo (`C:`, `Documentos`) sin desbordar el ancho de la ventana.

--------------------------------------------------------------------------------

## Technical Plan (Architecture)

La arquitectura conserva los tres crates existentes (`file-index-core`, `ntfs-index-service`, `desktop-search-ui`) y el canal Named Pipe (`\\.\pipe\ntfs_index_ipc`), sin añadir crates nuevos ni procesos auxiliares.

```text
+-----------------------------------------------------------------------------+
|                        desktop-search-ui (usuario estándar)                 |
|                                                                             |
|  [AppState + shortcuts.rs]  ──> scanning_drives_mask (por unidad)           |
|                             ──> OpenInMain (Ctrl+Shift+Enter)               |
|                                                                             |
|  [VsyncPacer (vsync.rs)]    ──> Condvar (0% idle) + DwmFlush() / fallback   |
|         │                                                                   |
|         ├──> MainWindow (Direct2D + Info bar con badge unidad/filtro)       |
|         └──> FloatingBar (Direct2D + UpdateLayeredWindow, sin GPU extra)    |
|                           │ Named Pipe (\\.\pipe\ntfs_index_ipc)            |
+---------------------------|-------------------------------------------------+
                            v
+-----------------------------------------------------------------------------+
|                    ntfs-index-service (LocalSystem)                         |
|                                                                             |
|  [ServerContext]         rescan_epoch (por volumen) | active_gen (cancel.)  |
|  [MultiVolumeStore]      active_scans (RAII)        | is_scanning()         |
|    ├── VolumeWorker(C:) ──> MFT (FSCTL_ENUM_USN_DATA) + USN (timeout 1s)    |
|    └── VolumeWorker(D:) ──> MFT (FSCTL_ENUM_USN_DATA) + USN (timeout 1s)    |
|           - Exclusión: registros 0..=15 (≠5) + subárbol $Extend (reg. 11)   |
|                                                                             |
|  [Query Engine (file-index-core + store.rs)]                                |
|    1. Poda de volúmenes por unidad requerida (antes de escanear)            |
|    2. Escaneo paralelo memchr2 sobre names_blob (búfer plano de nombres)    |
|    3. Validación de path_clauses con caché transitoria por parent_idx       |
|    4. Ranking Top-K y bypass de penalización/omisión en rutas explícitas    |
+-----------------------------------------------------------------------------+
```

### 1. Correcciones de indexado multivolumen y exclusión `$Extend` (`crates/service`)

*   **Estado compartido de escaneo y reescaneo independiente:** El contador de reescaneo pasa a un entero monotónico de época en el contexto del servicio (`rescan_epoch`); cada trabajador de volumen compara su última época procesada contra la época global para garantizar que **todos** los volúmenes reescaneen. El booleano `scanning` en `MultiVolumeStore` se reemplaza por un contador atómico de escaneos activos controlado por una guardia RAII y consultado desde `pipe_server.rs` mediante `is_scanning()`. El tiempo de espera de lectura del journal USN se corrige a `1` segundo para que volúmenes sin escrituras observen `rescan_epoch` de inmediato.
*   **Exclusión segura de metadatos NTFS:** El filtro de metadatos internos excluye los registros MFT reservados `0..=15` (preservando la raíz `5`) y, durante la construcción del árbol MFT y la aplicación de eventos USN, descarta cualquier entrada cuyo padre o cadena de ancestros corresponda al registro `11` (`$Extend`). Así quedan excluidos `$MFT`, `$LogFile`, `$Bitmap`, `$UsnJrnl`, `$ObjId`, `$Quota`, `$Reparse`, `$RmMetadata` y `$TxfLog`, mientras se indexan `$Recycle.Bin` y archivos reales con prefijo `$`.
*   **Progreso multivolumen en UI:** `AppState` rastrea las unidades en escaneo mediante una máscara de bits por letra de unidad al recibir `ScanProgress`, manteniendo activo el estado de escaneo hasta que todos los volúmenes reporten `100 %`.

### 2. Búsqueda por unidad y ruta (`crates/core` + `crates/service`)

*   **Gramática integrada en `OrClause`:** Los filtros de unidad (`C:`, `D:`) y de ruta (`C:\Windows\System32`, `docs/contrato`, `path:users`, `"C:\Program Files"`) se representan como variantes de término dentro de la estructura `OrClause` ya existente. Con esto se heredan automáticamente el tokenizado con comillas, las disyunciones (`|`) y las negaciones (`!`) sin duplicar el parser.
*   **Evaluación eficiente sin prefiltro destructivo:**
    1.  Si todas las cláusulas requieren una única unidad, el motor omite el resto de volúmenes en todas las rutas de consulta de `MultiVolumeStore`.
    2.  Si la consulta incluye términos de nombre, el escaneo paralelo `memchr2` sobre `names_blob` (el búfer plano de nombres UTF-8 mapeado en `mmap`) reduce las entradas al subconjunto coincidente por nombre antes de reconstruir la ruta padre.
    3.  Si la consulta es únicamente de unidad (`C:`), se toma la ruta directa sin ordenamiento por relevancia ni materialización de índices.
    4.  Si la consulta es de ruta sin términos de nombre (`D:\Proyectos`, `path:Downloads`), una caché transitoria por consulta indexada por directorio padre (`parent_idx`) memoriza si cada directorio cumple `path_clauses`, evitando reconstruir rutas completas repetidamente para archivos hermanos y respetando la cancelación atómica por generación de consulta (`active_gen`, contador que se incrementa en cada nueva consulta para abortar escaneos obsoletos).
*   **Alineación de relevancia, omisiones y resaltado:** Cuando existe una cláusula de ruta positiva explícita, el puntuador omite la penalización de rutas de sistema (`NOISY_MARKERS`) y `store.rs` omite los `omission_patterns` (recibidos desde `config.toml` por IPC) cuya subcadena coincida con la ruta pedida (por ejemplo `C:\$Recycle.Bin`). Tanto la puntuación de nombre como el resaltado visual en UI ignoran tokens de unidad, ruta y negación para no degradar ni resaltar erróneamente los nombres de archivo.

### 3. Sincronización nativa de animaciones vía `DwmFlush()` (`crates/ui`)

*   **Desacoplamiento del temporizador de 64 Hz:** Un único hilo auxiliar (`VsyncPacer`) permanece dormido en una `Condvar` cuando no hay animaciones activas (`< 0.1 %` CPU). Mientras `FloatingBar` o `MainWindow` animan, el hilo espera el pulso vertical del compositor de Windows (`DwmFlush()`) y notifica al hilo de UI con un único mensaje coalescido en vuelo (`WM_VSYNC_TICK`).
*   **Fallback y cierre seguro:** Si `DwmFlush()` devuelve error o retorna en menos de `1 ms` (entornos RDP básicos o sesión bloqueada sin compositor DWM), el sincronizador cambia temporalmente a un paso de `16 ms` para evitar bucles activos al 100 % de CPU. Al cerrar la aplicación, el hilo recibe señal de parada, despierta y se une limpiamente.

### 4. Flujo `FloatingBar` → `MainWindow` y refinamiento de `Info bar` (`crates/ui`)

*   **Handoff reutilizando la ruta existente:** `FloatingBar` expone el atajo local `Ctrl+Shift+Enter` (`OpenInMain` en `shortcuts.rs`), que reutiliza `AppState::on_open_main_window()` limpiando únicamente los campos propios de la cápsula y disparando una recarga de 64 filas que preserva `query`, `filter`, `scroll_offset` y `selected_row`.
*   **Indicadores en `Info bar`:** La barra de estado inferior de `MainWindow` muestra un indicador compacto cuando hay una unidad o filtro activo (`C:`, `Imágenes`, etc.) tanto en la vista resumen como en la vista de archivo seleccionado, aplicando truncado con elipsis dentro del ancho fijo de la barra.

### Impacto estimado en memoria (RAM privada)

| Componente v1.1 | Impacto estimado (`PrivateMemorySize64`) | Notas |
| :--- | :---: | :--- |
| **Correcciones multivolumen + filtro `$Extend`** | **~0 MB** | Solo contadores atómicos y verificación de ancestros durante escaneo/USN |
| **Búsqueda por unidad/ruta + caché transitoria por consulta** | **0 MB persistentes** *(~32–64 KB temporales durante consulta de ruta)* | La caché por `parent_idx` se libera al terminar cada consulta |
| **`VsyncPacer` (`DwmFlush()` sobre renderizador actual)** | **~0 MB** | Reutiliza `dwmapi.dll` ya enlazado; no carga D3D11/DXGI/DirectComposition |
| **Total combinado objetivo (`1–2M` entradas)** | **≤ 50 MB** | Conserva el presupuesto base v1 |

--------------------------------------------------------------------------------

## Alternatives Considered

### Alternative A: Backend dual GPU (`D3D11` + `DXGI` + `DirectComposition`) con tercer `HWND` para animaciones > 60 Hz

*   **Pros:** Evita la copia de mapa de bits DIB por cuadro de `UpdateLayeredWindow` durante la animación de `FloatingBar`.
*   **Cons:** La causa raíz del límite de 64 Hz es `SetTimer(..., 10)` y no `UpdateLayeredWindow`. Añadir `D3D11`/`DXGI`/`DirectComposition` exige carga dinámica `/DELAYLOAD` para no inflar la RAM al arrancar, duplica `IconSet` por dominio de recursos Direct2D, requiere `WM_NCHITTEST` manual para transparencia, añade recuperación ante `DXGI_ERROR_DEVICE_REMOVED` y retiene DLLs del controlador GPU en memoria privada hasta reiniciar el proceso.
*   **Reason for Rejection:** Descartado por complejidad y coste de memoria desproporcionados frente a `DwmFlush()` sobre el renderizador existente (~0 MB extra y 0 DLLs nuevas). Solo se reconsideraría si un perfilado empírico a 240 Hz demostrase pérdida sostenida de cuadros con `UpdateLayeredWindow`.

### Alternative B: Incluir `PreviewWindow` (QuickLook) y `folder_tree` (árbol inline) en esta misma especificación v1.1

*   **Pros:** Entrega todas las capacidades visuales y de búsqueda en una sola iteración.
*   **Cons:** Mezcla correcciones críticas del indexador/buscador con un host COM `IPreviewHandler` (aislamiento de procesos, hilos STA, seguridad MOTW), decodificación multimedia y un sistema de proyección de árbol sobre paginación virtual de 64 filas, multiplicando riesgos y bloqueadores antes de estabilizar el motor base.
*   **Reason for Rejection:** Desacoplado en especificaciones independientes (`v1.2` y `v1.3` en `## Future Improvements`) para consolidar primero el buscador v1.1 en fases incrementales verificables.

### Alternative C: Coalescencia stateful intra-lote de eventos USN (`coalesce_usn_batch`)

*   **Pros:** Elimina pares `Create` + `Delete` en el mismo lote antes de tocar `VolumeStore`.
*   **Cons:** No existe un cuello de botella medido (el servicio ya lee lotes de 500 registros, `apply_usn` ya elimina deltas al borrar y la UI aplica debounce de 350 ms), mientras introduce una máquina de estados por `FRN` con riesgo de perder eliminaciones reales sobre entradas existentes o desfasar `last_usn`.
*   **Reason for Rejection:** Descartado por YAGNI; el ruido de vista ya se controla con `omission_patterns` reversibles y debounce en UI.

### Alternative D: Parseo crudo de la `$MFT` para expandir hardlinks (`WinSxS`)

*   **Pros:** Iguala el conteo exacto de Everything listando cada atributo `$FILE_NAME` por separado.
*   **Cons:** Exige implementar parseo binario de registros NTFS (fixups USA, *data runs* y `$ATTRIBUTE_LIST`), duplica cientos de miles de entradas de sistema en `WinSxS` y eleva el riesgo en volúmenes fragmentados.
*   **Reason for Rejection:** Se conserva `FSCTL_ENUM_USN_DATA`, corrigiendo únicamente la sincronización multivolumen y el filtro de metadatos `$Extend`.

--------------------------------------------------------------------------------

## Risks & Mitigations

| Riesgo | Impacto | Mitigación |
| :--- | :--- | :--- |
| **Hijos de `$Extend` (`$UsnJrnl`, `$RmMetadata`, `$TxfLog`) injertados en `C:\`** | Contaminación de resultados raíz con metadatos internos NTFS. | Excluir `rec < 16 && rec != 5` **y** todo descendiente del registro `11` (`$Extend`) durante la construcción MFT y la ingesta USN (incluyendo profundidad arbitraria bajo `$Extend` con límite anti-ciclo). |
| **Latencia alta en consultas solo de ruta (`path:Downloads`, `D:\Proyectos`) sobre 2M de entradas** | Escaneos > 100 ms si se reconstruye la ruta completa por cada archivo. | Memorizar la evaluación de ruta por `parent_idx` en una caché transitoria por consulta (solo ~5–10 % de las entradas son directorios) y comprobar cancelación atómica `active_gen` periódicamente durante el escaneo. |
| **Bucle activo al 100 % de CPU si `DwmFlush()` falla o retorna al instante (RDP / sesión bloqueada)** | Consumo elevado de CPU durante animaciones. | Medir duración y `Result` de `DwmFlush()`: si falla o tarda `< 1 ms`, aplicar `sleep(16 ms)` automático; además, coalescer `WM_VSYNC_TICK` mediante una bandera `AtomicBool` para evitar saturar la cola de mensajes a 240 Hz. |
| **Volumen secundario inactivo bloqueado en `FSCTL_READ_USN_JOURNAL` al pedir `Rescan`** | Un volumen sin escrituras no iniciaría el reescaneo hasta recibir actividad en disco. | Corregir `READ_USN_JOURNAL_DATA_V0.Timeout` a `1` segundo para que cada trabajador verifique `rescan_epoch` y `stop` al menos una vez por segundo. |
| **Indicador de escaneo apagado prematuramente en UI multivolumen** | La UI muestra el índice como listo mientras `C:` aún escanea. | Mantener `active_scans: AtomicUsize` en `MultiVolumeStore` y rastrear unidades activas en `AppState::scanning_drives_mask` hasta que todas completen `100 %`. |

--------------------------------------------------------------------------------

## Non-Functional Requirements

*   **Memoria:** Objetivo de **≤ 50 MB** de `PrivateMemorySize64` combinado (`ntfs-index-service.exe` + `desktop-search-ui.exe`) sobre un índice de `1–2M` de entradas en modo reposo con `MainWindow` abierta.
*   **Latencia de consulta:** Objetivo **< 15 ms** para consultas con filtro de unidad + término de nombre sobre 2M de entradas en SSD (mediante poda de volúmenes no coincidentes + escaneo paralelo `memchr2`); cancelación inmediata vía `active_gen` en consultas solo de ruta.
*   **CPU en reposo:** **< 0.1 %** de CPU para `desktop-search-ui.exe` fuera de animaciones (`VsyncPacer` dormido en `Condvar`, cero mensajes `WM_VSYNC_TICK` emitidos en reposo).
*   **Compatibilidad retroactiva:** Sin cambios incompatibles en `config.toml` ni en el protocolo IPC (`\\.\pipe\ntfs_index_ipc`).

--------------------------------------------------------------------------------

## Additional Resources

*   Diseño base del indexador NTFS y arquitectura v1: [`ntfs-file-indexer-design.md`](./ntfs-file-indexer-design.md)

## Future Improvements

*   **Especificación v1.2 — Previsualización externa estilo QuickLook (`PreviewWindow`):** Ventana externa opt-in activable por atajo personalizable (`Alt+V` por defecto) con proveedores por nivel (imágenes WIC en hilo `COINIT_MULTITHREADED` con tope `GetSize()` y `FILE_SHARE_DELETE`, texto 32 KB UTF-8/UTF-16 descartando binarios; y, bajo opt-in separado, `IPreviewHandler` aislado con `CLSCTX_LOCAL_SERVER`, `AssocQueryStringW`, `IInitializeWithStream`, feature `Win32_UI_Shell_PropertiesSystem` y timeout de aislamiento STA).
*   **Especificación v1.3 — Expansión inline de carpetas (`folder_tree`):** Despliegue en `MainWindow` (`depth = 1`, acordeón de 1 carpeta abierta, enumeración bajo demanda `FindFirstFileW` detenida en `cap + 1` con prefijo `\\?\` y tipo `InlineChildRow` independiente para no colisionar con la caché LRU `(drive, entry_idx)`).
*   **Evolución v2 fuera de búsqueda de archivos:** Lanzador de aplicaciones/ajustes de Windows, calculadora y conversor inline (`=`), comandos rápidos del sistema (`>`), cambiador de ventanas abiertas (`@`) e historial *frecency* (~200 rutas recientes).

--------------------------------------------------------------------------------

## Detailed Implementation Plan

El plan se ejecuta en **3 fases incrementales**, cada una dejando el workspace compilable y pasando `cargo clippy --workspace --all-targets -- -D warnings` y `cargo test --workspace`.

---

### Fase 1: Motor de consultas por unidad/ruta y ranking (`file-index-core`)

#### 1. `crates/core/src/query.rs` (Modify)

*   **Type / Scope:** Core query parser & matcher (`file-index-core`).
*   **Proposed Changes:**
    *   Extender `TermKind` con dos nuevas variantes dentro del sistema existente `OrClause` / `Term`:
        *   `Drive(u8)` (letra ASCII en mayúscula, p. ej. `b'C'`).
        *   `Path { pattern: String, case_sensitive: bool }` (patrón normalizado a `\`, en minúsculas si `!case_sensitive`).
    *   En `parse_term` / `Query::parse` (aprovechando `tokenize()` existente para rutas con espacios entre comillas como `"C:\Program Files"`):
        *   Token de unidad exacta (`"C:"`, `"d:"`) → `TermKind::Drive(letter.to_ascii_uppercase())`.
        *   Ruta absoluta (`"C:\Windows\System32"`, `"D:/Proyectos"`) → si el resto tras `X:` está vacío, `Drive(X)`; si tiene segmentos tras `X:\` o `X:/`, emitir tanto `Drive(X)` como `Path` (normalizando `/` a `\`) dentro de la evaluación del término. **No** inyectar el último segmento como filtro obligatorio sobre `names_blob`.
        *   Token con prefijo `path:` o que contenga `\` o `/` → `TermKind::Path` (soportando negación `!` y `case:` existentes en `parse_term`).
    *   Añadir helpers públicos en `Query`:
        *   `pub fn required_drive(&self) -> Option<u8>`: devuelve `Some(d)` únicamente cuando todas las ramas de `clauses` exigen la misma unidad positiva `d` (permite omitir otros volúmenes en `O(1)` por volumen sin romper `C: | D:` ni `!C:`).
        *   `pub fn has_path_clauses(&self) -> bool` y `pub fn has_positive_path_clause(&self) -> bool`.
        *   `pub fn has_name_terms(&self) -> bool`: `true` si existe al menos un término positivo de nombre (no `Drive` ni `Path`).
        *   `pub fn matches_entry(&self, drive_letter: u8, parent_path: &str, name: &str, is_dir: bool) -> bool`: evalúa todas las `OrClause` (incluyendo `Drive` y `Path` sobre `parent_path` + `\` + `name` sin asignar `String` cuando `parent_path` ya termina en `\`).
        *   `pub fn matches_name_prefilter(&self, name: &str, is_dir: bool) -> bool`: evalúa únicamente cláusulas de nombre y `FilterKind` durante el escaneo paralelo sobre `names_blob` (los términos `Drive`/`Path` se tratan como potencialmente verdaderos en el prefiltro y se validan en fase 2).
        *   `pub fn explicit_path_patterns(&self) -> Vec<&str>`: devuelve los patrones positivos de `TermKind::Path` para detectar bypass de `omit_patterns`.
    *   Mantener `Query::is_empty()` devolviendo `self.clauses.is_empty() && self.filter == FilterKind::All` (por tanto `Query::parse("C:", FilterKind::All).is_empty() == false`).

#### 2. `crates/core/src/relevance.rs` (Modify)

*   **Type / Scope:** Shared relevance scorer (`file-index-core`).
*   **Proposed Changes:**
    *   Definir la firma única `pub fn score_path_for_query(parent_path: &str, explicit_path_scope: bool) -> (i32, u8)`:
        *   Cuando `explicit_path_scope == true`, omitir el bloque `NOISY_MARKERS` (`(-55, 2)`) y continuar hacia `USER_MARKERS` (`(40, 0)`) o el retorno por defecto `(0, 1)`.
        *   Conservar `pub fn score_path_only(parent_path: &str) -> (i32, u8)` delegando a `score_path_for_query(parent_path, false)` para compatibilidad.
    *   Añadir `pub fn classify_match_relevance_scoped(name: &str, parent_path: &str, query: &str, is_dir: bool, explicit_path_scope: bool) -> MatchRelevance` (manteniendo `classify_match_relevance` delegando con `false`).
    *   En `score_name_only`: al elegir `first_token`, omitir tokens que contengan `:`, `\`, `/` o inicien con `!`, para que consultas como `D: facturas/2026 .pdf` o `!temp informe` puntúen el nombre contra `.pdf` / `informe` en lugar del token de ruta o negación.

#### 3. `crates/core/tests/index_and_query_tests.rs` (Modify)

*   **Type / Scope:** Unit tests (`file-index-core`).
*   **Proposed Changes:**
    *   Añadir pruebas unitarias para:
        *   `C:`, `c:` (normalización a mayúscula), `!Query::parse("C:", FilterKind::All).is_empty()` y `required_drive()`.
        *   `C:\Windows\System32 notepad` (verificando que `notepad.exe` en `C:\Windows\System32` coincide).
        *   `D:\Proyectos` vs `D:\Proyectos\` (sin barra final y con barra final), `docs/contrato`, `"C:\Program Files\App"`, `path:users`, `!path:temp`, `C: | D: informe`.
        *   `score_path_for_query` con `explicit_path_scope = true` sobre `C:\Windows\System32` (devolviendo `(0, 1)`, no `(-55, 2)`) y `score_name_only` con `D: facturas/2026 .pdf`.

*   **Checkpoint Fase 1:** `cargo clippy -p file-index-core --all-targets -- -D warnings` y `cargo test -p file-index-core`.

---

### Fase 2: Indexado multivolumen, exclusión `$Extend` y ejecución de rutas (`ntfs-index-service`)

#### 4. `crates/service/src/ntfs_parse.rs` (Modify)

*   **Type / Scope:** NTFS USN record parser (`ntfs-index-service`).
*   **Proposed Changes:**
    *   Definir `pub const NTFS_EXTEND_RECORD_NUM: u64 = 11;` y `pub fn frn_record_num(frn: u64) -> u64 { frn & 0x0000_FFFF_FFFF_FFFF }`.
    *   Corregir `is_internal_ntfs_metadata(frn: u64, _name: &str) -> bool` para evaluar `let rec = frn_record_num(frn); rec < 16 && rec != NTFS_ROOT_RECORD_NUM` (eliminando `|| name.starts_with('$')`).
    *   Añadir `pub fn is_extend_record(frn: u64) -> bool { frn_record_num(frn) == NTFS_EXTEND_RECORD_NUM }`.

#### 5. `crates/service/src/ntfs.rs` (Modify)

*   **Type / Scope:** Win32 NTFS IOCTL wrapper (`ntfs-index-service`).
*   **Proposed Changes:**
    *   Renombrar el parámetro `timeout_ms: u64` de `read_usn_batch` a `timeout_secs: u64` (coincidiendo con la semántica en segundos de `READ_USN_JOURNAL_DATA_V0.Timeout`) y actualizar la llamada en `crates/service/src/main.rs` a `1` segundo para que volúmenes inactivos verifiquen `rescan_epoch` y `stop` en `≤ 1 s`.

#### 6. `crates/service/src/store.rs` (Modify)

*   **Type / Scope:** Multi-volume index store & query engine (`ntfs-index-service`).
*   **Proposed Changes:**
    *   **Exclusión del subárbol `$Extend`:**
        *   En `VolumeStore::build_from_items`: antes de construir la tabla padre→hijo, identificar todas las entradas cuyo `parent_frn` o cadena de ancestros (con cota máxima de profundidad 64 contra ciclos) alcanza `NTFS_EXTEND_RECORD_NUM` (`11`), y excluirlas junto con `rec < 16 && rec != 5` para evitar que `$UsnJrnl`, `$ObjId`, `$Quota`, `$Reparse`, `$RmMetadata` o `$TxfLog` queden huérfanos bajo `C:\`.
        *   En `VolumeStore::apply_usn`: mantener un pequeño `HashSet<u64>` de FRNs excluidos bajo `$Extend` (inicializado con `parent_frn` de registro `11`) y descartar cualquier evento USN cuyo `frn` o `parent_frn` pertenezca a `$Extend`.
    *   **Estado de escaneo atómico:**
        *   Reemplazar `pub scanning: bool` en `MultiVolumeStore` por `active_scans: Arc<AtomicUsize>` con métodos `pub fn is_scanning(&self) -> bool`, `pub fn begin_scan(&self) -> ScanGuard` (guardia RAII que hace `fetch_add(1)` al crear y `fetch_sub(1)` en `Drop`).
    *   **Ejecución de consultas por unidad y ruta:**
        *   En los **4 bucles** `for vol in &self.volumes` de `MultiVolumeStore::query`: si `q.required_drive()` devuelve `Some(d)` y `vol.drive_letter != d`, omitir el volumen antes de escanear.
        *   En `MultiVolumeStore::query`: condicionar `needs_relevance_sort` a `q.has_name_terms()` (de modo que `C:` solo haga streaming directo sin ordenar 1M+ entradas).
        *   Cuando `q.has_path_clauses()` sea `true`:
            *   Evaluar `q.matches_entry(vol.drive_letter, &parent_buf, name, is_dir)` **antes** de incrementar `matched` y antes de la poda Top-K (tanto en ramas con `has_omit` como `!has_omit`, en `base` y en `deltas`, y en `query_rows` / `query_top_k_relevance` / ordenamiento ligero `Name`/`Location`).
            *   Usar una caché transitoria por consulta indexada por `parent_idx` (`HashMap<u32, bool>` o arreglo de mapeo directo acotado) para evitar reconstruir rutas repetidas para archivos del mismo directorio durante consultas solo de ruta, verificando `active_gen` periódicamente.
            *   Pasar `q.has_positive_path_clause()` a `score_path_for_query(&parent_buf, explicit_path_scope)`.
            *   Si `q.has_positive_path_clause()` es `true`, filtrar los `omit_patterns` de la consulta descartando cualquier patrón cuya subcadena aparezca en `q.explicit_path_patterns()` (permitiendo encontrar `C:\$Recycle.Bin` cuando se busca explícitamente).

#### 7. `crates/service/src/pipe_server.rs` (Modify)

*   **Type / Scope:** Named Pipe IPC server (`ntfs-index-service`).
*   **Proposed Changes:**
    *   Actualizar las 3 lecturas de `scanning` (`try_trigger_rescan` línea 77, `ClientRequest::Status` línea 101 y `ClientRequest::SetPaused` línea 111) para usar `guard.is_scanning()` / `s.is_scanning()`.

#### 8. `crates/service/src/main.rs` (Modify)

*   **Type / Scope:** Multivolume worker orchestration (`ntfs-index-service`).
*   **Proposed Changes:**
    *   Reemplazar `force_rescan: Arc<AtomicBool>` por `rescan_epoch: Arc<AtomicU64>` (incrementado con `fetch_add(1, Ordering::Release)` en el callback de `Rescan`); cada `run_volume_worker` mantiene `last_seen_epoch: u64` local para que **todos** los volúmenes (`C:`, `D:`, ...) ejecuten el reescaneo sin competir por la bandera.
    *   Adquirir `let _scan_guard = store.read().unwrap().begin_scan();` al iniciar cada escaneo de volumen para garantizar decremento automático incluso en caso de error.
    *   Pasar `timeout_secs = 1` a `ntfs::read_usn_batch`.

#### 9. `crates/service/tests/ipc_and_store_tests.rs` (Modify)

*   **Type / Scope:** Integration & store tests (`ntfs-index-service`).
*   **Proposed Changes:**
    *   Actualizar prueba de `ntfs_parse` verificando que registros `0..=15` (excepto `5` / `NTFS_ROOT_RECORD_NUM`) se filtran, `$Recycle.Bin` y `$schema.json` con `rec >= 16` fuera de `$Extend` se conservan, y un hijo de `$Extend` (`$UsnJrnl` con `rec = 240`, `parent_frn` con `rec = 11`) es excluido y no aparece bajo `C:\`.
    *   Añadir prueba unitaria de `ScanGuard` (`0 → 1 → 2 → 1 → 0`, incluyendo liberación anticipada por salida temprana) y de `rescan_epoch` disparando dos trabajadores simulados.
    *   Añadir prueba multivolumen (`C:` y `D:` simultáneos) verificando `C:`, `D:\Docs`, `C:\Windows\System32 notepad`, `C: | D: informe`, `!path:temp` y bypass de `omit_patterns` al consultar explícitamente `C:\$Recycle.Bin`.

*   **Checkpoint Fase 2:** `cargo clippy -p file-index-core -p ntfs-index-service --all-targets -- -D warnings` y `cargo test -p file-index-core -p ntfs-index-service`.

---

### Fase 3: Sincronización `DwmFlush()`, progreso multivolumen, atajo `OpenInMain` e `Info bar` (`desktop-search-ui`)

#### 10. `crates/ui/src/vsync.rs` (Create)

*   **Type / Scope:** Native-refresh animation pacer (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Implementar `VsyncPacer` usando `windows::Win32::Graphics::Dwm::DwmFlush` (ya habilitado en `crates/ui/Cargo.toml` sin añadir nuevos crates ni features):
        *   Hilo único que duerme en `Mutex<PacerState>` + `Condvar` cuando `active == false` (`< 0.1 %` CPU en reposo).
        *   Mientras `active == true`, ejecuta `DwmFlush()`; si falla o retorna en `< 1 ms`, duerme `16 ms` (fallback seguro para RDP/sesión bloqueada).
        *   Comprueba `tick_in_flight: Arc<AtomicBool>` antes de enviar `PostMessageW(target_hwnd, WM_VSYNC_TICK, ...)` (`WM_VSYNC_TICK = WM_USER + 5`), evitando saturar la cola de mensajes en monitores de 240 Hz; el hilo de UI limpia `tick_in_flight` al procesar `WM_VSYNC_TICK`.
        *   Implementar `set_active(bool, HWND)` y `shutdown()` (`stop = true`, `notify_all()`, `join()`) en `Drop`.

#### 11. `crates/ui/src/shortcuts.rs` (Modify)

*   **Type / Scope:** Centralized window-local keyboard shortcuts (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Añadir variante `ShortcutCommand::OpenInMain` resuelta para `Ctrl+Shift+Enter` cuando la vista activa es `FloatingBar`.

#### 12. `crates/ui/src/format_helpers.rs` (Modify)

*   **Type / Scope:** Text highlight helpers (`desktop-search-ui`).
*   **Proposed Changes:**
    *   En `find_query_match_ranges`: ignorar tokens que sean filtros de unidad (`X:`), prefijos de ruta (`path:...` o que contengan `\`/`/`) o tokens negados (`!...`), evitando resaltados espurios sobre el nombre del archivo.

#### 13. `crates/ui/src/state.rs` (Modify)

*   **Type / Scope:** UI state machine (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Añadir `pub scanning_drives_mask: u32` y `pub drive_progress: [u8; 26]` con método `pub fn on_scan_progress(&mut self, drive: u8, percent: u8, total_entries: u64)` que actualiza el bit de esa unidad, mantiene `self.scanning = self.scanning_drives_mask != 0` y calcula `self.scan_percent` como promedio entero de las unidades activas (100 cuando la máscara vuelve a 0).
    *   En `AppState::on_open_main_window(&mut self)` (ya existente): asegurar la limpieza de estado exclusivo de `FloatingBar` (`action_focus = RowActionFocus::None`, `entrance_active = false`) conservando intactos `query`, `filter`, `scroll_offset`, `selected_row` y `rows`.

#### 14. `crates/ui/src/renderer.rs` & `crates/ui/src/main.rs` (Modify)

*   **Type / Scope:** Direct2D rendering & Win32 message loop (`desktop-search-ui`).
*   **Proposed Changes:**
    *   En `renderer.rs`:
        *   En la `Info bar` de `MainWindow` (tanto en la rama de fila seleccionada como en la rama de resumen): extraer la unidad activa vía `Query::parse(&state.query, state.filter).required_drive()` y mostrar un badge compacto de unidad/filtro (`C:`, `Imágenes`, etc.) respetando el ancho fijo de la barra con truncado determinista por elipsis.
    *   En `main.rs`:
        *   Integrar `VsyncPacer` (`mod vsync;`), reemplazar `SetTimer(..., ANIM_TIMER_ID, 10, ...)` en `start_anim_timer()` / `stop_anim_timer()` por `pacer.set_active(true/false, hwnd)`, procesar `WM_VSYNC_TICK` avanzando la animación y limpiando `tick_in_flight`, y llamar a `pacer.shutdown()` en `WM_DESTROY`.
        *   En `ServiceEvent::ScanProgress`: delegar a `self.state.on_scan_progress(drive, percent, entries)` en lugar de `self.state.scanning = percent < 100`.
        *   Conectar `ShortcutCommand::OpenInMain` en `FloatingBar` a `self.state.on_open_main_window()` seguido de una consulta de `limit = 64` sin reiniciar `scroll_offset` ni `selected_row`.

#### 15. `crates/ui/tests/ui_state_tests.rs` (Modify)

*   **Type / Scope:** UI state, shortcut & helper tests (`desktop-search-ui`).
*   **Proposed Changes:**
    *   Añadir pruebas unitarias para:
        *   `AppState::on_scan_progress` con dos volúmenes (`C:` al `40 %`, `D:` al `100 %` → `scanning == true`; luego `C:` al `100 %` → `scanning == false`).
        *   `shortcuts::resolve_shortcut` devolviendo `ShortcutCommand::OpenInMain` para `Ctrl+Shift+Enter` en `FloatingBar`.
        *   `AppState::on_open_main_window` preservando `query`, `filter`, `scroll_offset` y `selected_row` mientras limpia `action_focus`.
        *   `find_query_match_ranges` omitiendo `C:`, `docs/contrato` y `!temp` al resaltar `notepad.exe`.

*   **Checkpoint Fase 3:** `cargo clippy --workspace --all-targets -- -D warnings` y `cargo test --workspace`.

---

### Verification Plan

*   **Compilación y empaquetado:**
    *   `cargo build --workspace --release`
    *   `powershell -ExecutionPolicy Bypass -File .\scripts\build-installer.ps1` *(requiere Inno Setup / `ISCC.exe` instalado si se regenera el instalador; verificar generación sin errores de `dist\FileSearch-Setup.exe`)*.
*   **Análisis estático y linting:**
    *   `cargo clippy --workspace --all-targets -- -D warnings` (0 errores, 0 advertencias).
*   **Pruebas unitarias e integración:**
    *   `cargo test --workspace` (todas las pruebas existentes + nuevas pruebas de Fase 1, Fase 2 y Fase 3).
*   **Verificación manual y de rendimiento:**
    *   **Presupuesto de RAM base (`1–2M` entradas, `MainWindow` abierta en reposo tras finalizar escaneo):** ejecutar en PowerShell:
        `Get-Process ntfs-index-service, desktop-search-ui | Select-Object Name, @{N='Privada_MB';E={[math]::Round($_.PrivateMemorySize64/1MB,2)}}`
        y confirmar que la suma de `Privada_MB` sea **≤ 50 MB**.
    *   **Paridad `C:` y `D:` y exclusión `$Extend`:** consultar `C:\Windows\System32 notepad`, `D:`, `C:\$Recycle.Bin` y `$UsnJrnl` (confirmando que `$UsnJrnl` devuelve 0 resultados y `$Recycle.Bin` devuelve resultados al pedirlo explícitamente); ejecutar `Reescanear índice` y confirmar que `ScanProgress` alcanza `100 %` en cada volumen antes de apagar el indicador de escaneo.
    *   **Fluidez nativa `DwmFlush()` y CPU en reposo:** abrir y expandir `FloatingBar` en monitor > 60 Hz y confirmar cadencia de ticks `WM_VSYNC_TICK` acorde al refresco del monitor; dejar la app inactiva 10 s y confirmar **< 0.1 %** de CPU y cero ticks `WM_VSYNC_TICK`.
    *   **Handoff `FloatingBar` → `MainWindow` e `Info bar`:** buscar `C: .pdf` en `FloatingBar`, seleccionar una fila, pulsar `Ctrl+Shift+Enter` y verificar que `MainWindow` carga la página de 64 filas conservando búsqueda/selección y mostrando el badge `C:` en la `Info bar`.

--------------------------------------------------------------------------------

*Drafted and resolved with EGM*
