<p align="center">
  <img src="docs/assets/logo.svg" alt="JustFind logo" width="88" height="88" />
</p>

<h1 align="center">JustFind</h1>

<p align="center">
  <strong>Búsqueda instantánea NTFS en Rust.</strong><br />
  Buscador local de archivos y lanzador de aplicaciones en milisegundos con interfaz híbrida nativa para Windows 10 y 11.
</p>

<p align="center">
  <a href="#funciones">Funciones</a> ·
  <a href="#instalación">Instalación</a> ·
  <a href="#inicio-rápido">Inicio rápido</a> ·
  <a href="#lo-más-destacado">Destacados</a> ·
  <a href="docs/designs/ntfs-file-indexer-design.md">Arquitectura</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-stable%20x64-3B82F6?style=flat-square&labelColor=24292f" alt="Rust" />
  <img src="https://img.shields.io/badge/Plataforma-Windows%2010%20%2F%2011-3B82F6?style=flat-square&labelColor=24292f" alt="Windows 10 / 11" />
  <img src="https://img.shields.io/badge/RAM%20privada-%E2%89%A4%2050%20MB-3B82F6?style=flat-square&labelColor=24292f" alt="RAM menor o igual a 50 MB" />
</p>

JustFind indexa directamente la tabla maestra de archivos (`$MFT`) de NTFS y escucha cambios en tiempo real con el diario `USN` mediante un servicio liviano en segundo plano. Inspirado en la velocidad de Voidtools Everything, ofrece una experiencia híbrida (ventana completa y cápsula flotante invocable desde cualquier aplicación) sin superar ~50 MB de RAM privada combinada.

**Requiere Windows 10/11 (x64) con volúmenes NTFS y privilegios de administrador una sola vez para instalar el servicio de indexado.**

<p align="center">
  <img src="docs/assets/main-dark.jpg" alt="JustFind — Ventana principal con más de 2 millones de archivos indexados" width="760" />
</p>

<details>
  <summary><strong>Ver en acción</strong> — Cápsula compacta y variantes de tema</summary>
  <p align="center">
    <img src="docs/assets/floating-compact.png" alt="Cápsula de búsqueda flotante compacta" width="560" />
  </p>
  <p align="center">
    <img src="docs/assets/main-obsidian.jpg" alt="JustFind — Tema Obsidiana" width="370" />
    <img src="docs/assets/main-midnight.jpg" alt="JustFind — Tema Midnight" width="370" />
  </p>
</details>

<p align="center">
  <a href="#funciones">Funciones</a> ·
  <a href="#instalación">Instalación</a> ·
  <a href="#inicio-rápido">Inicio rápido</a> ·
  <a href="#lo-más-destacado">Lo más destacado</a> ·
  <a href="#ayuda-y-documentación">Documentación</a> ·
  <a href="#contribuir-y-licencia">Contribuir</a>
</p>

---

## Funciones

| Función | Qué puedes hacer |
| :--- | :--- |
| **Indexado NTFS en tiempo real** | Escanea millones de rutas desde la `$MFT` en segundos y actualiza creaciones, borrados y renombrados al instante con `USN Journal`. |
| **Ranking inteligente Top-K** | Prioriza archivos personales sobre librerías y documentación interna, con plegado de acentos (`album` → `Álbum`), orden natural Unicode multivolumen (`C:` + `D:`) y ruta rápida ASCII sin asignaciones. |
| **Interfaz híbrida** | Alterna entre ventana completa (recuerda tamaño, posición y maximizado) y cápsula flotante con animación VSync (`DwmFlush`). Ambos atajos (`Alt + Space` y `Ctrl + Shift + Enter`) son personalizables. |
| **Filtros y sintaxis rápida** | Busca por disco o ruta (`C:`, `docs/contrato`, `*.png`), filtra por categorías (`Imágenes`, `Documentos`, `Audio y video`, `Comprimidos`, `Código`, `Ejecutables`, carpetas) o usa operadores (`ext:`, `folder:`, `file:`, `\|`, `!`). |
| **Columnas fijas y orden universal** | Reordena `Nombre`, `Ubicación`, `Tipo`, `Tamaño` y `Fecha` sin deformar anchos al redimensionar, ordena ascendente/descendente en **todas** las columnas con flechas SVG y usa scroll horizontal debajo de la *info bar* cuando exceden el ancho visible. |
| **Info bar en cápsula** | Cápsula ajustada al contenido sin bordes sobrantes, con etiquetas configurables (`Tipo`, `Tamaño`, `Ubicación`, `Modificado`, `Creado`, `Atributos`, `Disco`) y clic para copiar o abrir en el Explorador. |
| **Lanzador híbrido de apps e iconos reales** | Busca y abre apps de Windows, juegos y Microsoft Store (`FOLDERID_AppsFolder`) en modo híbrido o solo apps con prefijo configurable (`>`), ordenadas por *frecency* y con logotipos reales extraídos en segundo plano (`SIIGBF_ICONONLY`) para apps y `.exe`/`.lnk`/`.msi`. |
| **Ajustes en cascada y temas reales** | Menús flotantes nativos con animación de resorte, *fade* y triángulo seguro, modo `Dark / Light / Sistema` con transición *Expanding Label*, 22 temas oficiales (Catppuccin, Dracula, Nord, Tokyo Night, Vesper, Solarized, GitHub Light, etc.) filtrados por polaridad, importación local desde Windows Terminal / VS Code / JSON y selector HSV + `#HEX` con guardado de presets propios. |
| **Consumo estricto de memoria** | Usa un índice `mmap` en disco y carga metadatos solo para el lote visible en pantalla (~10 KB en UI), liberando memoria al ocultarse a la bandeja. |
| **Vista previa con QuickLook / PowerToys Peek** | Previsualiza al instante con `Ctrl + Space` (personalizable) mediante Named Pipe de **QuickLook** (con seguimiento opcional) o **PowerToys Peek** (`PowerToys.Peek.UI.exe`, compatible con selección múltiple), sin incrustar visores en memoria. |
| **Árbol de carpetas y conteo exacto** | Muestra archivos y subcarpetas directos al seleccionar una carpeta (`Info bar` y pie flotante) y despliega subcarpetas multinivel bajo demanda en `MainWindow` (`→` / `←` o chevron, con scroll propio y autocentrado). |
| **Productividad y seguridad nativa** | Selección múltiple (márgenes laterales y auto-scroll en bordes hasta 500 elementos), *Drag & Drop* con vista previa apilada nativa (`CF_HDROP`), historial de 25 búsquedas, exportación CSV/TXT, respaldo automático `config.toml.bak`, recuperación ante fallos (`crash.log`) y apertura segura de carpetas protegidas (`Prefetch`). |

---

## Instalación

### Opción 1 — Compilar y empaquetar el instalador nativo (`.exe`)

Requiere **Rust** (`stable-x86_64-pc-windows-msvc`) y **Visual Studio C++ Build Tools**:

```powershell
git clone https://github.com/Noukah/JustFind.git
cd JustFind
powershell -ExecutionPolicy Bypass -File .\scripts\build-installer.ps1
.\dist\FileSearch-Setup.exe
```

### Opción 2 — Ejecutar directamente en desarrollo

```powershell
cargo build --workspace --release
# En una PowerShell como Administrador:
.\target\release\ntfs-index-service.exe console
# En otra ventana normal:
.\target\release\desktop-search-ui.exe
```

---

## Inicio rápido

1. Ejecuta `FileSearch-Setup.exe`, elige tu carpeta de instalación y marca si deseas iniciar JustFind con Windows.
2. Espera unos segundos a que `NtfsIndexService` complete la lectura inicial de tus discos NTFS (verás el progreso real `%` en la barra inferior).
3. Pulsa **`Alt + Space`** desde cualquier ventana para abrir la búsqueda flotante, escribe para filtrar y usa `↑`/`↓` + `Enter` para abrir, **`→`** para elegir **`Carpeta`** / **`Copiar`**, o **`Ctrl + Shift + Enter`** para saltar a la ventana principal (ambos atajos editables en Configuración).

---

## Lo más destacado

### Barra flotante antialiaseada con acciones rápidas

La cápsula flotante ajusta su altura dinámicamente entre **1 y 9 resultados**, resalta todas las palabras coincidentes y permite navegar con `↑`/`↓`/`←`/`→` o clic derecho nativo del sistema para abrir, copiar ruta o revelar en el Explorador sin salir de tu flujo.

<p align="center">
  <img src="docs/assets/floating-expanded.jpg" alt="JustFind — Barra flotante desplegada con badges, tamaños, fechas relativas y acciones" width="420" />
</p>

### Menús en cascada, temas reales y selector HSV (`Background`, `Foreground`, `Accent`)

Abre `⋮` para navegar por **Temas**, **Idioma**, **Atajos** y **Más** con menús flotantes nativos y triángulo seguro. Elige entre 22 temas oficiales (o importa automáticamente tus esquemas de Windows Terminal / VS Code / `%AppData%\NtfsFileSearch\themes\`), edita colores con el selector HSV o `#HEX` y guarda tus propios presets manteniendo sincronizados el marco de Windows y la barra flotante.

<p align="center">
  <img src="docs/assets/main-forest.jpg" alt="JustFind — Ventana principal con tema Forest, resaltado contrastado y columnas personalizadas" width="520" />
</p>

---

## Ayuda y documentación

| Si quieres… | Lee |
| :--- | :--- |
| Entender la arquitectura interna (`$MFT`, `USN`, `mmap`, IPC) | [docs/designs/ntfs-file-indexer-design.md](docs/designs/ntfs-file-indexer-design.md) |
| Ver refinamientos v1.1 (multivolumen, rutas, VSync y roadmap) | [docs/designs/file-search-refinements-and-preview.md](docs/designs/file-search-refinements-and-preview.md) |
| Ver diseño v1.2–v1.4 (QuickLook, árbol inline y productividad) | [docs/designs/quicklook-folder-tree-and-productivity.md](docs/designs/quicklook-folder-tree-and-productivity.md) |
| Consultar o modificar los atajos de teclado | [crates/ui/src/shortcuts.rs](crates/ui/src/shortcuts.rs) |
| Revisar operadores de consulta y filtros por categoría | [crates/core/src/query.rs](crates/core/src/query.rs) |
| Ver cómo se puntúa la relevancia Top-K | [crates/core/src/relevance.rs](crates/core/src/relevance.rs) |
| Compilar el instalador único de Windows | [scripts/build-installer.ps1](scripts/build-installer.ps1) |

---

## Contribuir y licencia

Las contribuciones, reportes de errores y sugerencias de diseño son bienvenidos mediante *Issues* y *Pull Requests*. Antes de enviar cambios, verifica que el workspace compile limpio y pase todas las pruebas:

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

**Licencia:** Dual [MIT](LICENSE-MIT) o [Apache-2.0](LICENSE-APACHE) (a tu elección). Ver avisos de terceros en [THIRD_PARTY_LICENSES](THIRD_PARTY_LICENSES).

<p align="center">
  <a href="https://www.star-history.com/#Noukah/JustFind&Date">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Noukah/JustFind&type=Date&theme=dark" />
      <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Noukah/JustFind&type=Date" />
      <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Noukah/JustFind&type=Date" width="680" />
    </picture>
  </a>
</p>
