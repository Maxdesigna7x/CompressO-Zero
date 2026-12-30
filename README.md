# CompressO Zero

Recreación nativa 1-a-1 de la interfaz y flujo de [CompressO](https://github.com/codeforreal1/compressO) migrada a la **arquitectura Zero (Opción C)**: Rust puro + protocolo Wayland directo (`zero-engine`) + rasterizador propio, sin WebKit2GTK, sin GTK3/GTK4, sin JavaScript y sin XWayland.

## Comparativa medida en el mismo equipo

| Métrica | CompressO original (Tauri + WebKit2GTK) | CompressO Zero (Rust + Wayland directo) |
|---|---:|---:|
| **Peso en disco** | 498 MB (+202 MB herramientas) | **4,6 MB** |
| **Bibliotecas dinámicas (`ldd`)** | 130 `.so` (627 empaquetadas) | **5** (`libc`, `libm`, `libgcc_s`, `ld-linux`, `vdso`) |
| **Protocolo gráfico** | X11 / XWayland forzado | **Wayland nativo** |
| **Primer fotograma en Wayland** | Segundos | **5,4 – 10,5 ms** |
| **Motor de interfaz** | GTK3 + WebKit2GTK 4.1 + React/Framer Motion | Rasterizador software propio (`ab_glyph` + SHM `memfd`) |

## Características implementadas

- **Estética 1-a-1 de CompressO:** paleta oficial (`#FF8400` naranja primario, `#FF6AE7` acento, fondo OLED `#000000` y modo claro `#FFFFFF`), tipografía **Poppins**, dropzone con borde discontinuo, layout de trabajo en 2 columnas y resumen de ahorro con flecha curva y porcentaje en grande.
- **Vídeo, Imagen y Audio:** soporte para `MP4`, `MKV`, `MOV`, `WEBM`, `GIF`, `PNG`, `JPG`, `WEBP`, `AVIF`, `MP3`, `OPUS`, `AAC`, `FLAC` y `OGG`.
- **Presets y Target Size:** `Tiny`, `Balanced`, `High Quality` y `Target Size` (cálculo automático de bitrate para vídeo y búsqueda binaria de calidad para imágenes).
- **Aceleración por hardware:** detección asíncrona en segundo plano de `NVENC` / `VAAPI` sin bloquear el arranque.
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

# Medir tiempo hasta el primer fotograma en Wayland (ms)
compresso-zero --bench
```

## Licencia

Distribuido bajo licencia **AGPL-3.0-only**, respetando la licencia de [codeforreal1/compressO](https://github.com/codeforreal1/compressO). El motor Wayland en `zero-engine/` conserva su licencia `GPL-3.0-or-later`.
