# FeatherFind

> *Búsqueda peso pluma:* un buscador instantáneo de archivos para Windows escrito íntegramente en **Rust**, inspirado en la velocidad legendaria de **Voidtools Everything**, con una interfaz moderna híbrida y un enfoque estricto en eficiencia de memoria.

---

## Inspiración

**Voidtools Everything** demostró que buscar entre millones de archivos en Windows puede ser instantáneo cuando se aprovecha directamente la tabla maestra de archivos (`$MFT`) y el diario de cambios (`USN Journal`) de NTFS en lugar de recorrer carpetas una por una.

**FeatherFind** nace como un homenaje y una reinterpretación moderna de esa idea: conservar la filosofía de búsqueda en milisegundos y la arquitectura limpia de servicio + cliente sin privilegios, explorando hasta dónde se puede llevar la **eficiencia de memoria**, la **estética nativa** y una **experiencia de uso híbrida** (ventana clásica + barra flotante rápida) usando Rust desde cero.

---

## Lenguaje y arquitectura

Todo el proyecto está escrito en **100 % Rust** (`stable-x86_64-pc-windows-msvc`), dividido en crates pequeños y bien separados:

- **`crates/core`** — Motor de búsqueda paralelo (`memchr2`), formato binario en disco **SoA (Structure of Arrays)** mapeado con `mmap` y protocolo IPC con validación estricta de tamaño. *(Diseñado para ser multiplataforma.)*
- **`crates/service`** — Servicio nativo de Windows (`LocalSystem`) que lee la `$MFT` de volúmenes NTFS, mantiene el índice sincronizado en tiempo real mediante `USN Journal` y atiende consultas por Named Pipe (`\\.\pipe\rust_everything_ipc`).
- **`crates/ui`** — Cliente gráfico sin privilegios elevados renderizado directamente sobre **Win32 + Direct2D + DirectWrite** (sin Electron, sin navegador embebido y sin motores pesados), con **~12–18 MB de RAM privada** en la interfaz.
- **`crates/installer`** — Asistente instalador nativo de Windows en un solo `.exe` (~2.1 MB) que empaqueta ambos ejecutables, solicita UAC una sola vez, instala el servicio y registra el desinstalador en Configuración de Windows.

---

## ¿Qué cambia y qué aporta de nuevo?

Sin perder el respeto por Everything ni por otros buscadores de escritorio, este proyecto explora un enfoque distinto en cinco áreas clave:

### 1. Experiencia híbrida: Ventana completa + Barra flotante tipo Spotlight
Además de la ventana clásica con tabla de resultados y menús (`Archivo`, `Ver`, `Filtros`, `Opciones`), incluye una **barra flotante minimalista** invocable desde cualquier aplicación mediante un **atajo global personalizable** (usando `RegisterHotKey` nativo de Windows):
- Aparece como una cápsula compacta con **antialiasing alfa real de 8 bits** (`WS_EX_LAYERED` + `UpdateLayeredWindow`, sin dientes de sierra).
- Se despliega y contrae con animación fluida a **60+ Hz** al empezar a escribir.
- Si está vacía, se oculta automáticamente al presionar `Esc` o hacer clic fuera; si ya escribiste texto, conserva tu búsqueda al cambiar a otra ventana para que puedas consultar sin perder el contexto.

### 2. Consumo de memoria estrictamente acotado (≤ 50 MB privados)
- **Índice `mmap` SoA en disco:** Los nombres y punteros viven en archivos binarios mapeados en memoria (`%ProgramData%\RustEverything`), evitando duplicar el árbol completo en el heap.
- **Metadatos bajo demanda en lote acotado (~10 KB RAM):** Las fechas de modificación y tamaños se consultan únicamente para el lote visible (~64 filas) con reemplazo atómico sin parpadeos; al scrollear, el lote anterior se descarga automáticamente.
- **Trim automático en bandeja:** Al cerrar la ventana principal hacia la bandeja del sistema, la UI libera su *working set* (`EmptyWorkingSet`) manteniéndose lista para el atajo global con consumo mínimo.
- **Medición real en Windows:** ~12–18 MB privados en `everything-ui.exe` y ~29 MB privados en `everything-service.exe` (~47 MB combinados con todo el disco indexado).

### 3. Estética unificada, personalizable y 100 % nativa
- **Diseño tokenizado desde Figma:** Dos temas unificados (`Oscuro` y `Claro`) con sincronización automática del modo oscuro en la barra de título nativa del sistema (`DWMWA_USE_IMMERSIVE_DARK_MODE`).
- **Controles nativos del sistema:** Barra de título nativa redimensionable, menú contextual real de Windows (`IContextMenu` al clic derecho o `Shift + F10`) e iconos nativos del sistema operativo por tipo de archivo (`SHGetFileInfoW`).
- **`Info bar` contextual y flexible:** Cápsula inferior que adapta dinámicamente su ancho: muestra el total de archivos indexados cuando navegas, y al seleccionar un archivo muestra a simple vista `Nombre • Tamaño/Carpeta • Ubicación • Fecha de modificación`.
- **Columnas interactivas:** Encabezados (`Nombre | Ubicación | Fecha de modificación`) con separadores arrastrables y ordenamiento ascendente/descendente (`▲`/`▼`) sin reservar memoria permanente adicional.

### 4. Scroll en vivo por contrapresión y actualizaciones sin ruido
- **Scroll fluido `O(1)` con *backpressure*:** Al arrastrar la píldora vertical (lento o rápido) o usar trackpad de precisión / rueda del mouse, la UI sincroniza el flujo de consultas con el servicio sin descartar respuestas ni encolar peticiones obsoletas, usando una curva biyectiva que mantiene movimiento visible incluso en listas de millones de archivos.
- **Actualizaciones USN con debounce y pausa visual:** Los cambios del sistema de archivos se agrupan en lotes (`350 ms`) y esperan mientras escribes o haces scroll para evitar saltos en la vista sin perder ningún evento.
- **Result Omissions y Pausa de actualizaciones:** Permite ocultar carpetas ruidosas (`Temp`, `Cache`, `$Recycle.Bin`, `.tmp`) en tiempo real sin reindexar, y pausar/reanudar la actualización del índice desde `Opciones`.

### 5. Tabla unificada de atajos modernos (preparada para multiplataforma)
Todos los atajos de edición, navegación y acciones viven en una única tabla lógica (`crates/ui/src/shortcuts.rs`) desacoplada del sistema operativo:
- **Edición en búsqueda:** `Ctrl + S` / `Ctrl + A` (seleccionar todo), `Ctrl + C/X/V`, `Ctrl + Backspace` (borrar palabra), `←/→/Home/End` (con `Shift` para selección visual).
- **Navegación y acciones:** `↑/↓` con auto-scroll, `PageUp`/`PageDown`, `Ctrl + Home`/`End`, `Enter` (abrir), `Ctrl + Enter` (mostrar en carpeta), `Ctrl + Shift + C` (copiar ruta), `Shift + F10` (menú contextual), `Ctrl + F`/`L`, `F5`, `Ctrl + ,` (configuración) y `F11`.

---

## Comparativa rápida frente al enfoque clásico

| Aspecto | Enfoque clásico | FeatherFind |
| :--- | :--- | :--- |
| **Lenguaje** | C / Win32 clásico | **Rust** (seguridad de memoria, sin GC) |
| **Renderizado UI** | Controles Win32 / GDI | **Win32 + Direct2D + DirectWrite** (acelerado, 60 Hz) |
| **Modos de uso** | Ventana principal | **Híbrido:** Ventana completa + **Barra flotante antialiaseada** |
| **Metadatos en RAM** | Caché amplia en memoria | **Lote visible acotado (~64 filas, ~10 KB)** con swap atómico |
| **Estética y temas** | Clásica del sistema | **Tokens modernos (Figma)**, Oscuro/Claro + `Info bar` contextual |
| **Actualización en scroll** | Lista completa en memoria | **Paginación `O(1)` + *backpressure*** sobre `mmap` |
| **Instalación** | Instalador dedicado | **Asistente nativo único en Rust** (`RustEverything-Setup.exe`) |

---

## Instalación rápida

### Opción 1 — Instalador nativo (`.exe` único)
Genera y ejecuta el asistente instalador de Windows:
```powershell
.\scripts\build-installer.ps1
.\dist\RustEverything-Setup.exe
```
El asistente permite aceptar términos, elegir el disco/carpeta de destino (`C:`, `D:`, etc.), crear accesos directos y registrar el servicio + desinstalador en Configuración de Windows.

### Opción 2 — Compilación manual desde código fuente

**Requisitos:** Windows 10/11 (`x86_64`), Rust (`stable-x86_64-pc-windows-msvc`) y Visual Studio Build Tools (Windows SDK).

```powershell
# Ejecutar pruebas del workspace
cargo test --workspace

# Compilar en modo release
cargo build --workspace --release
```

Instalar el servicio de Windows (en PowerShell como **Administrador**):
```powershell
.\target\release\everything-service.exe install
.\target\release\everything-ui.exe
```

Modo de depuración en consola (sin registrar el servicio):
```powershell
.\target\release\everything-service.exe console
.\target\release\everything-ui.exe
```

> **Aviso de privacidad en equipos compartidos:** al igual que cualquier indexador basado en la `$MFT` de NTFS, el servicio lee nombres y rutas a nivel de volumen sin filtrar por ACL de usuario. Los nombres de archivos de otros perfiles pueden aparecer en resultados, aunque Windows mantiene intactos los permisos NTFS al intentar abrirlos.

---

## Estado y hoja de ruta

- **Windows (`x86_64`):** Funcional, compilado y empaquetado con instalador nativo.
- **macOS y Linux:** La capa `core` (índice `mmap`, búsqueda paralela, IPC) y la lógica de UI (`state`, `config`, `i18n`, `shortcuts`) ya están desacopladas para facilitar futuros backends nativos (`FSEvents`/`AppKit` en macOS y `fanotify`/`Wayland-X11` en Linux).
