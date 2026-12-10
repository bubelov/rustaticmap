# rustaticmap

Render static map images (PNG/JPEG) from [OpenFreeMap](https://openfreemap.org/)
styles, powered by [MapLibre Native](https://maplibre.org/maplibre-native/).

## Features

- The five hosted OpenFreeMap styles: `liberty`, `bright`, `positron`, `dark`,
  `fiord`.
- Center, zoom, bearing, pitch, and exact output size in pixels.
- PNG and JPEG output.
- An async library API for embedding the renderer without the HTTP server.

## Why OpenFreeMap

[OpenFreeMap](https://openfreemap.org/) is the best free public vector tile
service. You can start using it without an API key or an account, and there is
no paid tier hiding behind the free one. It is run as a public good for the
open source community, and it's what I use for the FOSS apps I'm working on.

It's also easy to self-host. You can run the whole stack, styles and tiles
included, on your own hardware, so there is no vendor lock-in. If the public
instance disappears tomorrow, you can keep serving the same maps from your own
server without changing a single client.

OpenFreeMap is laser focused on tile delivery, which is exactly why a static
maps API is explicitly out of scope for it. That's the gap this project fills.
It takes OpenFreeMap styles and tiles and renders finished images from them.
The name is short for Rust plus static map.

## Why MapLibre Native

Rendering a map server-side means running a real vector graphics pipeline, one
that parses the style, fetches and decodes vector tiles, lays out labels with
fonts and shaping, rasterizes symbols, and composites the result. There's no way
around a full engine, and [MapLibre Native](https://maplibre.org/maplibre-native/)
is the only mature one available.

## Requirements

- Rust 1.90 or newer.
- A C++ toolchain and CMake: the `maplibre_native` crate compiles MapLibre
  Native from source (about 9 minutes on 16 cores, ~3 GB of build artifacts).
- On Linux, OpenGL/EGL development libraries and the usual native
  dependencies. On macOS, MapLibre Native renders through Metal instead.

On Arch Linux:

```sh
sudo pacman -S --needed base-devel cmake ninja git mesa libglvnd libuv \
  libpng libjpeg-turbo libwebp icu curl zlib
```

On Debian/Ubuntu:

```sh
sudo apt install build-essential cmake ninja-build git libegl1-mesa-dev \
  libgl1-mesa-dev libuv1-dev libcurl4-openssl-dev libicu-dev libpng-dev \
  libjpeg-dev libwebp-dev zlib1g-dev
```

## Build

```sh
cargo build
cargo test
```

The repository is a Cargo workspace: `crates/rustaticmap` is the library and
`crates/rustaticmap-server` is the HTTP service.

On Linux (x86_64, arm64) and Apple Silicon macOS, `MLN_PRECOMPILE=1` downloads
a prebuilt MapLibre Native core instead of compiling it from source:

```sh
MLN_PRECOMPILE=1 cargo build
```

## Run

An axum service renders static map snapshots on demand:

```sh
cargo run
```

Endpoints:

- `GET /` — the image

The service renders one image at a time and queues up to 100 requests behind
the active render. When the queue is full, new requests get
`503 Service Unavailable` with `Retry-After: 1` instead of being queued, so a
slow render cannot build an unbounded backlog.

Query parameters:

| Parameter | Default | Description |
| --- | --- | --- |
| `lat`, `lon` | required | Map center |
| `zoom` | `10` | MapLibre zoom |
| `width`, `height` | `1200x630` | Output size in pixels, max 2048 |
| `style` | `liberty` | OpenFreeMap style name |
| `format` | `png` | `png`, `jpg`, or `jpeg` |
| `quality` | `85` | JPEG quality, 1–100 |
| `bearing` | `0` | Map rotation in degrees clockwise from north: `0` = north up, `90` = east up. Values wrap, so `-90` is equivalent to `270`. |
| `pitch` | `0` | Camera tilt in degrees: `0` = straight down, `85` = near-horizon. Accepted range: `0`–`85`. |

Examples:

```
/?lat=7.95&lon=98.35&zoom=11&width=1200&height=630
/?lat=7.8804&lon=98.3923&zoom=17&width=600&height=315&format=jpeg
/?lat=52.52&lon=13.405&zoom=12&style=positron
```

## Library

The crate is also usable without the HTTP server:

```rust
let png = rustaticmap::render(rustaticmap::Request {
    zoom: Some(12.0),
    ..rustaticmap::Request::at(52.52, 13.405)
})
.await?;
```

`Request` mirrors the query parameters, including `format` and `quality`. The
free `render` function uses a shared renderer that draws one image at a time;
use `rustaticmap::Renderer::with_concurrency` to allow more. On headless hosts,
set `EGL_PLATFORM=surfaceless` before the first render, as the server does.

## Deployment

An example deployment on a small headless Arch Linux host (1 vCPU / 1 GB is
enough for low-volume use, with software rendering).

Build and install the binary:

```sh
cargo build --release -p rustaticmap-server
sudo install -Dm755 target/release/rustaticmap /usr/local/bin/rustaticmap
```

Install the runtime packages and the systemd unit:

```sh
sudo pacman -S --needed caddy mesa libglvnd libuv libpng libjpeg-turbo libwebp \
  icu curl zlib

sudo tee /etc/systemd/system/rustaticmap.service >/dev/null <<'EOF'
[Unit]
Description=rustaticmap static map renderer
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
DynamicUser=yes
CacheDirectory=rustaticmap

ExecStart=rustaticmap
Restart=on-failure

ProtectSystem=strict

[Install]
WantedBy=multi-user.target
EOF

sudo systemctl daemon-reload
sudo systemctl enable --now rustaticmap
```

Check it:

```sh
curl -fsS 'http://127.0.0.1:8080/?lat=7.95&lon=98.35&zoom=11' -o /tmp/map.png
```

Put Caddy in front:

```sh
sudo tee /etc/caddy/Caddyfile >/dev/null <<'EOF'
staticmap.btcmap.org {
	encode zstd gzip
	reverse_proxy 127.0.0.1:8080
}
EOF

sudo caddy validate --config /etc/caddy/Caddyfile
sudo systemctl enable --now caddy
```

Caddy obtains a certificate automatically. Ports 80 and 443 must be reachable
from the internet (including any provider-level cloud firewall).

Notes:

- The unit uses `DynamicUser=yes`: systemd creates and removes the service
  account automatically, and manages its shader cache in
  `/var/cache/rustaticmap`.
- The HTTP API caps images at 2048×2048 pixels.

## Attribution

OpenFreeMap requires attribution:

> [OpenFreeMap](https://openfreemap.org) [© OpenMapTiles](https://www.openmaptiles.org/) Data from [OpenStreetMap](https://www.openstreetmap.org/copyright)

MapLibre does not draw attribution text into rendered images, so add it
yourself when publishing them.

## License

Copyright © 2026 Igor Bubelov.

Licensed under the [GNU Affero General Public License v3.0 only](LICENSE).

Because this is a network service, the AGPL requires anyone who runs a
modified version and lets others interact with it over a network to offer the
corresponding source under the same license.
