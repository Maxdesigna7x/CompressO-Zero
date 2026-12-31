# CompressO Zero

Versión nativa de la interfaz y el flujo de [CompressO](https://github.com/codeforreal1/compressO) migrada a la **arquitectura Zero (Opción C)**: Rust puro + protocolo Wayland directo (`zero-engine`) + rasterizador propio, sin WebKit2GTK, sin GTK3/GTK4, sin JavaScript y sin XWayland.

![Cola de vídeo e imagen con ajustes de calidad y formato de salida](capturas/cola.png)

![Zona para añadir archivos a CompressO Zero](capturas/inicio.png)

## Comparativa medida en el mismo equipo

| Métrica | CompressO original (Tauri + WebKit2GTK) | CompressO Zero (Rust + Wayland directo) |
|---|---:|---:|
| **Peso en disco** | 498 MB (+202 MB herramientas) | **4,6 MB** |
| **Bibliotecas dinámicas (`ldd`)** | 130 `.so` (627 empaquetadas) | **5** (`libc`, `libm`, `libgcc_s`, `ld-linux`, `vdso`) |
| **Protocolo gráfico** | X11 / XWayland forzado | **Wayland nativo** |
| **Primer fotograma en Wayland** | Segundos | **5,4 – 10,5 ms** |
| **Motor de interfaz** | GTK3 + WebKit2GTK 4.1 + React/Framer Motion | Rasterizador software propio (`ab_glyph` + SHM `memfd`) |

## Características implementadas

- **Interfaz de CompressO** con dos columnas, temas claro y oscuro, tonos neutros de OpenXplorer y tipografía Poppins Regular y SemiBold. El tema oscuro utiliza el azul `#74BEFF` para las acciones y `#1B3451` para destacar la selección. Las pestañas y el botón de proceso permanecen visibles al desplazar los ajustes.
- **Controles** con bordes suavizados, iconos filtrados a la escala de la pantalla y transiciones de 100 a 160 ms. Los botones se activan al soltar el puntero dentro de su área. Esc cierra el menú de perfiles o el diálogo abierto.
- **Vídeo, Imagen y Audio:** soporte para `MP4`, `MKV`, `MOV`, `WEBM`, `GIF`, `PNG`, `JPG`, `WEBP`, `AVIF`, `MP3`, `OPUS`, `AAC`, `FLAC` y `OGG`.
- **Perfiles de compresión** con `Standard`, `Tiny`, `High Quality` y `Target Size` (cálculo automático de bitrate para vídeo y búsqueda binaria de calidad para imágenes).
- **Aceleración por hardware:** detección asíncrona en segundo plano de `NVENC` / `VAAPI` sin bloquear el arranque.
- **Trim** abre una línea de tiempo bajo el vídeo. Haz doble clic sobre un tramo para dividirlo o en un hueco para añadir otro. Arrastra el centro para moverlo y los extremos para recortarlo. Usa la rueda para acercar, Supr para eliminar y Save para conservar la selección. Edit permite volver a ajustarla. Al desactivar Trim se descartan los cortes de ese archivo.
- **Comparador Before / After:** deslizador interactivo en tiempo real sobre la vista previa de imágenes comprimidas.
- **Procesamiento por lotes:** pestañas de filtro (`All`, `Video`, `Image`, `Audio`), progreso por archivo y cancelación inmediata de `ffmpeg`.
- **Integración nativa en Linux:** Drag & Drop Wayland, portapapeles (`Ctrl+V`), selector de archivos `xdg-portal` (`Ctrl+O`), inhibición de suspensión mientras comprime, historial persistente y configuración en `~/.config/compresso-zero/config.json`.

## Compilar e instalar

Requisitos en el sistema: `ffmpeg` y `ffprobe` (y opcionalmente `avifenc` para AVIF ultrarrápido).

```bash
cargo build --release
./install.sh
```

## Comandos útiles

```bash
# Abrir archivos directamente
compresso-zero video.mp4 imagen.png

# Desactivar las animaciones de los controles
ZERO_REDUCED_MOTION=1 compresso-zero

# Medir tiempo hasta el primer fotograma en Wayland (ms)
compresso-zero --bench
```

## Licencia

Distribuido bajo licencia **AGPL-3.0-only**, respetando la licencia de [codeforreal1/compressO](https://github.com/codeforreal1/compressO). El motor Wayland en `zero-engine/` conserva su licencia `GPL-3.0-or-later`.

Las fuentes [Poppins](https://github.com/google/fonts/tree/main/ofl/poppins) se distribuyen con su [licencia SIL Open Font License 1.1](assets/Poppins-OFL.txt).
