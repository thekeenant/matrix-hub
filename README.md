# Matrix Hub

Matrix Hub is a Rust-based, dual-core embedded application designed for the ESP32 (using ESP-IDF) to drive a HUB75 LED matrix display. It acts as a smart display hub featuring various built-in apps, web-based configuration, and hardware gesture controls.

![Demo](assets/demo.gif)


## Features

- **High-Performance Rendering**: Utilizes ESP32's dual cores. Core 1 is dedicated entirely to high-priority display driving and DMA memory management, ensuring smooth, flicker-free rendering. Core 0 handles application logic, networking, and asynchronous tasks.
- **Built-in Apps**:
  - **MTA**: Real-time subway arrivals and transit information, with the weather taking a turn after the stations.
  - **Plasma**: A mesmerizing, math-based plasma visualizer.
  - **Particles**: A physics-based particle system.
  - **Settings**: Device information and configuration.
- **Hardware Controls**:
  - **Gesture Support**: Integrated LIS3DH accelerometer for swipe and tilt gesture detection.
  - **Physical Buttons**: Up/Down GPIO buttons for manual navigation.
- **Network & Configuration**:
  - Built-in WiFi management with a Captive Portal for easy network setup.
  - A modern, responsive web frontend built with Preact and Vite for device configuration.
  - Protocol Buffers (protobuf) used for efficient communication.

## Hardware Requirements

- **Microcontroller**: ESP32-S3 with PSRAM (developed on an Adafruit MatrixPortal S3)
- **Display**: 128x32 HUB75 LED Matrix Display
- **Sensors**: LIS3DH Accelerometer (I2C)
- **Input**: Tactile buttons (GPIO)

### Default Pinout

| Component | Pin(s) |
| :--- | :--- |
| **I2C (LIS3DH)** | SDA: GPIO16, SCL: GPIO17 |
| **Buttons** | Up: GPIO6, Down: GPIO7 |

*(Refer to `src/config.rs` for the HUB75 display pin configuration).*

## Software Requirements

- [Rust](https://rustup.rs/) (v1.82+)
- `esp-idf` toolchain (installed via `esp-idf-sys` / `embuild`)
- [Node.js](https://nodejs.org/) & npm (for building the Preact frontend)

## Project Structure

- `core/`: Hardware-independent, host-tested logic (see [Testing](#testing)).
  - `core/src/apps/`: The apps (MTA, Plasma, Particles, Settings) and the `AppManager`.
  - `core/src/apps/mta/`: GTFS-RT feed parsing, routes, arrival-board rendering, and the weather screen (`weather/`).
  - `core/src/apps/script/`: Runs scripts sent to the sign (see [Scripts](#scripts)).
  - `core/src/control.rs`: The remote control commands (see [Remote Control](#remote-control)).
  - `core/src/buffer.rs`, `input.rs`, `net/`, `device_config.rs`: Framebuffer pool, gesture/debounce logic, DNS replies and HTTP body handling, config validation.
- `src/`: The firmware: hardware glue around `core`.
  - `src/platform.rs`: Safe wrappers around ESP-IDF APIs (the only home of raw FFI).
  - `src/display.rs`: HUB75 driver binding and the display thread.
  - `src/input.rs`: Button and accelerometer drivers.
  - `src/network/`: WiFi manager, captive-portal DNS server, mDNS announcement, HTTP client and server.
  - `src/mta.rs`: Feed and forecast downloads for the MTA app.
  - `src/script.rs`: The thread scripts run on.
  - `src/diag.rs`: Runtime diagnostics (watchdog, breadcrumbs, coredumps, `/api/debug`).
- `frontend/`: Preact/Vite web app for device configuration.
- `proto/`: Protocol Buffer definitions for data exchange.
- `components/`: ESP-IDF native components (e.g., HUB75 wrapper).
- `xtask/`: Repo tooling in Rust (`cargo xtask <command>`): build, deploy over WiFi, flash over USB, monitor a device, decode coredumps.
- `Dockerfile`, `compose.yml`: The pinned build environment, so one Docker command builds and deploys on any machine.
- `partitions.csv`: Flash layout (app, NVS, and a coredump partition).

## Building and Running

First, copy `.env.example` to `.env` and fill it in: the default WiFi network, the setup access point, the OTA password and the device's IP. These are compiled into the firmware (WiFi can be changed later from the web UI), and `.env` stays out of git.

### With Docker (any machine)

The only thing you need installed is Docker. From the repo root:

```bash
docker compose run --rm xtask
```

That builds the web UI and the firmware, then updates the device over WiFi. The first run builds the image and downloads ESP-IDF into a cache volume, which takes a while; later runs only rebuild what changed. Other commands take the same form, e.g. `docker compose run --rm xtask build` or `docker compose run --rm xtask monitor`.

The container writes build output into the checkout as uid 1000. On Linux, if your user has a different uid, build natively instead.

### Natively

Install the Rust ESP toolchain ([`espup`](https://github.com/esp-rs/espup)), `ldproxy` and `espflash`, plus Node and `protoc`, then:

```bash
cargo xtask build       # web UI + firmware
cargo xtask deploy      # build, then update the device over WiFi
cargo run --release     # build, then flash a board over USB
```

The device installs a WiFi update into its spare slot and restarts into it; if the new firmware doesn't come up healthy (WiFi + 60s running), it rolls back on its own. USB flashing writes the bootloader, partition table and app. On WSL, forward the board's USB port from Windows first with [`usbipd`](https://github.com/dorssel/usbipd-win) (`usbipd attach --wsl --busid <id>`).

## Remote Control

Other programs can choose what the sign shows. It answers at `http://matrix-hub.local` and announces itself over mDNS as `_matrix-hub._tcp`. Requests that change something need `Authorization: Bearer <CONTROL_TOKEN>` (from `.env`; empty turns them off).

- **`GET /api/control`**: what is showing, the brightness, and the names of every screen.
- **`POST /api/control`** with one JSON command:

  ```json
  {"action": "screen", "name": "weather", "seconds": 60}
  {"action": "message", "text": "Dinner's ready", "color": "#ffaa00", "seconds": 600}
  {"action": "brightness", "level": 50}
  {"action": "normal"}
  ```

- **`POST /api/picture?seconds=60&frame_ms=200`** with 1 to 24 raw frames of 128x32 RGB bytes.
- **`POST /api/script?seconds=60`** with the text of a script (see [Scripts](#scripts)).

A screen or message covers the current app, and either button dismisses it. A picture or a script becomes an app of its own: the buttons move away from it and back to it, and `{"action": "screen", "name": "picture"}` (or `"script"`) returns to it. It stays in the rotation until another picture or script replaces it or the sign restarts.

`seconds` is how long it stays on screen before the sign moves on. Without it, it stays until the next request or button press.

### Scripts

A script is a small [Rhai](https://rhai.rs/book/) program of up to 16 KB that runs once per frame and draws onto a black screen:

```rhai
paint(t, "x / 128 + t / 10", "1", "y / 64");
if weather != () {
    big_text(2, 8, `${weather.temperature}`, "#ffffff");
}
```

- **Values**: `t` (seconds since it started), `dt` (seconds since the last frame), `state` (a map that is kept between frames), `weather` (`temperature`, `high`, `low`, `summary`, `sky`, `is_day`, `is_wet`; `()` while there is no forecast) and `trains` (a list of `route`, `direction`, `destination`, `minutes`).
- **Drawing**: `fill(color)`, `pixel(x, y, color)`, `line(x1, y1, x2, y2, color)`, `rect(x, y, width, height, color)`, `circle(x, y, radius, color)`, and `text`, `medium_text` and `big_text` `(x, y, text, color)`. `text_width(text)` measures `text`. A color is `"#rrggbb"`, `rgb(r, g, b)` from 0 to 255 or `hsv(h, s, v)` from 0 to 1.
- **Whole screens**: `paint(t, hue, saturation, value)` colors every pixel from three formulas of `x`, `y` and `t`, much faster than a loop over `pixel`.

Scripts can't reach the network, the files or the settings. The first frame runs before the request is answered, so mistakes come back as the response. A script that takes over 500 ms for a frame is stopped. `GET /api/control` reports the frames per second and the error of the latest script.

## Testing

Hardware-independent logic lives in the `core/` crate (apps, MTA feed parsing and rendering, input interpretation, DNS replies, config validation, the frame pool). It builds for both the ESP32-S3 and your PC, and is tested on the PC with [googletest](https://crates.io/crates/googletest):

```bash
cd core
cargo test
cargo llvm-cov --fail-under-lines 100   # CI requires 100% line coverage
```

The MTA and weather renderers also have golden-image tests (`render_golden.rs` in `core/src/apps/mta/` and its `weather/`) that fail if any scenario's pixels change; after an intentional layout change, update the recorded fingerprints (run with `--nocapture` to print them). The firmware crate (`src/`) is the hardware glue around `core`: drivers, WiFi, servers, and diagnostics.

## Diagnostics

The device is built to explain its own failures, since it usually runs unattended:

- **Watchdog recovery**: if the main loop or display thread stops for 10s, or the background fetcher is stuck mid-fetch for 5 minutes, the device panics, saves a coredump to flash, and reboots.
- **`GET /api/debug`**: JSON health snapshot: uptime, reset reason, per-thread progress counters and current stage, heap usage and low-water marks, the FreeRTOS task list, the previous boot's last breadcrumbs, and a summary of any stored coredump.
- **`GET /api/coredump`** downloads the stored coredump; **`DELETE /api/coredump`** clears it.
- **`POST /api/debug/test-hang`** / **`POST /api/debug/test-hang-worker`** deliberately hang the main loop / fetcher to verify the pipeline end to end.

Host tools:

```bash
# Log health every 30s (e.g. overnight); flags stalls and reboots, and downloads
# any coredump alongside the firmware ELF it belongs to
cargo xtask monitor [device-ip] --elf <flashed-firmware.elf>

# Per-task backtraces from a coredump (installs the Xtensa GDB on first use)
cargo xtask decode-coredump <coredump.bin> <firmware.elf>
```

A coredump can only be decoded against the exact build that produced it, so `deploy` and `flash-usb` keep a copy of every ELF they flash in `logs/firmware-<version>.elf`.

## License

This project is licensed under the MIT License - see the [LICENSE](LICENSE) file for details.
