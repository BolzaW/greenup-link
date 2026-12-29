# Green'Up Link

[🇫🇷 Lire en Français](README.fr.md)

> [!CAUTION]
> ### ⚡ Critical Electrical Safety Warning & Disclaimer of Liability
> 
> **Mains Voltage Danger (230V / 400V):**
> Fatal electrical currents are present inside the charging station. **All physical interventions, opening of the station enclosure, hardware wiring, or modifications MUST strictly be performed with the main electrical supply completely turned OFF (mains circuit breaker switched off).** Always test and verify the complete absence of voltage before opening the unit. If you are not a qualified electrician, do not open the station.
> 
> **Disclaimer of Liability & "AS IS" Software:**
> - **Green'Up Link** is an independent community project provided on an **"AS IS" BASIS**, without warranties or conditions of any kind, whether express, implied, or statutory (including fitness for a particular purpose, safety, or reliability).
> - The author, developers, and contributors shall **under no circumstances be held liable** for any direct, indirect, incidental, special, exemplary, or consequential damages whatsoever (including, but not limited to, electrical shock, electrocution, personal injury, death, fire, electrical panel damage, vehicle or battery degradation, property damage, loss of manufacturer warranty, or data loss) resulting from the use, installation, modification, or inability to use this software, hardware, or documentation.
> - **The end user assumes total and sole responsibility for using this software and modifying any hardware.**
> 
> **Trademark Notice:** Green'Up Link is an independent, community-developed project and is not affiliated with, sponsored, or endorsed by Legrand. "Green'Up" and "Legrand" are registered trademarks of their respective owners.

## 📖 Project Overview

**Green'Up Link** is a lightweight, high-performance, independent software written in Rust. It can be installed directly on the official Legrand Communication Kit (reference 059056) to replace the manufacturer's software ("KitCom"), or on a **standard Raspberry Pi** (Pi Zero 2 W, Pi 3, Pi 4, etc.) running an official Raspberry Pi OS 64-bit Lite image connected via a USB cable (see the [DIY Communication Kit Guide](docs/KIT_COMMUNICATION_DIY.md)). 

<p align="center">
  <img src="docs/images/ui_demo.webp" alt="Green'Up Link Web UI Demo" width="750">
</p>

It communicates with the charging station's power board via an internal USB cable and exposes:
- A clean, responsive **local Web GUI** with live visualizer, charging controls (7A–32A), Linky TIC status, and an integrated real-time debug console (SSE log streaming).
- A comprehensive and documented **REST API** (see the [REST API Documentation](docs/GREENUP_LINK_REST_API.md)), perfect for home automation integration (Home Assistant, Jeedom, Node-RED, etc.).
- Complete **charging session history & visualization**: automatic high-fidelity recording (adaptive sampling saved as CSV and TXT summary), power curve chart visualizer, and single-click export (CSV, TXT, ZIP) directly from the Web GUI or REST API.
- Complete **log management** with daily rolling files (`greenup_YYYY-MM-DD.log`), 7-day automatic retention, and hot-reloadable log levels (`TRACE`, `DEBUG`, `INFO`, `WARN`, `ERROR`).
- **Experimental dual charge point support** with automatic USB discovery, dynamic serial workers, and independent loadpoint controls (*theoretical, untested on real hardware* — see [Hardware Compatibility Matrix](docs/COMPATIBLE_HARDWARE.md)).
- Native **MQTT client** with **Home Assistant MQTT Auto-Discovery**: instant plug-and-play integration with sensors, switches, current sliders, and Energy Dashboard without any manual YAML configuration (see [Home Assistant Integration Guide](docs/HOME_ASSISTANT_INTEGRATION.md) and [MQTT Guide](docs/GREENUP_LINK_MQTT.md)).
- Full compatibility with **EVCC** via MQTT or HTTP REST for solar smart charging and dynamic load balancing (see [EVCC Integration Guide](docs/EVCC_INTEGRATION.md)).
- **Raspberry Pi OverlayFS support** out of the box through configurable storage options (`max_sessions = 0`, `log_retention_days = 0`, `log_level = "WARN"`) that completely prevent disk writes and avoid RAM saturation on read-only systems.
- **Optional custom firmware support** (`custom_firmware = true` + `V00.X.X` via `greenup-flash`): unlocks native Linky **TIC Standard** telemetry (`TICInfo?`, `TICMode:0..4`), a **6.0 A PWM floor**, **0.1 A** current modulation, and on **`V00.11.92+`** ATmega2560 EEPROM lifetime counters (`SessionCount?` / startup-only `TotalEnergy?` recovery) plus 30 s TIC signal-loss expiration — while keeping stock Legrand compatibility 100% intact when disabled (see [Custom Firmware Serial Protocol](docs/CUSTOM_FIRMWARE_SERIAL_PROTOCOL.md)).

> [!NOTE]
> **Mobile Apps & Bluetooth Interface:**
> Green'Up Link does **not** replace the official Legrand mobile applications (**EV Charge Light** or the newer generation **EV Charge** introduced in early 2026), which communicate directly with the wallbox over Bluetooth. If you use one of these mobile apps and are unsure whether your station is equipped with the Communication Kit, you most likely do not have it: the IP Communication Kit (reference 059056) is an optional accessory sold separately.
> 
> A thorough reverse-engineering of the native Bluetooth protocol has been conducted (see the [Bluetooth Protocol Documentation](docs/PROTOCOL_BLE.md)). However, this protocol is currently not utilized by Green'Up Link because the internal USB serial bus is significantly more versatile and reliable for permanent home-automation supervision. This documentation is provided for reference and may serve other community projects.

## 🤔 Why this project?

Legrand Green'Up Premium charging stations feature solid and reliable hardware engineering: the industrial build quality, protective casing, electrical safety protections, and overall hardware reliability appear sound and robust for daily home charging. It is good hardware that performs well.

However, there is a striking contrast with the factory software. The official software stack bundled with the communication kit ("KitCom") comes from an earlier era: it feels heavy, sluggish, and difficult to interface with modern home automation systems. Furthermore, it relies on an aging software environment (Raspbian 9 "Stretch", Apache Tomcat 9, and an unmaintained Java runtime accumulating numerous known vulnerabilities).

Green'Up Link was created to give this good hardware the modern, lightweight, secure, and open software companion it deserves: a single Rust binary that is lightning-fast, resource-efficient, and grants full local ownership over your station.

## ⚠️ Current Limitations

This project is actively in development:
- **Scope of the software**: Green'Up Link only replaces the communication kit (software layer running on the Raspberry Pi). The charging station retains all of its native intelligence, electrical protections, and autonomous operation via its internal ATmega2560 power board.
- **Tested hardware**: Validated on the author's physical station: reference **058001** (single Type 2 socket, 7.4 kW single-phase, without domestic socket).
- **Type 2 compatibility**: All Green'up Premium stations should work nominally on their Type 2 socket.
- **Dual charge point stations**: Fully implemented in software (dual serial workers, dynamic USB discovery, independent sessions), but remains **experimental and physically untested on real hardware** (call for testers and bug reports!).
- **Domestic socket (Schuko) & Three-phase**: Theoretically implemented in Green'Up Link based on reverse-engineered firmware logic, but remains **experimental and physically untested on real hardware** due to lack of test equipment. User feedback and bug reports are very welcome!
- **Direct charging only**: No support for schedules / onboard time programming (use Home Assistant or EVCC to schedule charges instead).
- **Does NOT manage**: RFID badge readers, Modbus/RS485 MID energy metering, DLM, or OCPP protocols. If you need those professional/commercial features on a stock ATmega2560 firmware, see the alternative sibling project **[`greenup-everest`](https://github.com/BolzaW/greenup-everest)**.

## ✅ Compatibility

- **Operating System**:
  - Legrand official V1 image (hardware < September 2025): "Raspbian GNU/Linux 9 (stretch)" 32-bit (`armv7`, glibc 2.24). *(Note: the 32-bit legacy build is dedicated to these historical images).*
  - Legrand official V2 image (hardware ≥ September 2025): "Raspbian GNU/Linux 11 (bullseye)" 32-bit (`armv7`).
  - Modern Raspberry Pi OS: 64-bit (`aarch64`, Bullseye / Bookworm) Lite or Desktop.
- **Station hardware models**: Refer to the comprehensive [Hardware Compatibility Matrix](docs/COMPATIBLE_HARDWARE.md) for the complete reference list and support status (Full or Experimental).
- **Power board firmware**:
  - `FirmwareBoardA-V01;18;10.hex` (Tested and validated)
  - `FirmwareBoardA-V01;17;27.hex` (Tested and validated)
  - `FirmwareBoardA-V01;18;04.hex` (Theoretically compatible)
  - `FirmwareBoardA-V01;19;02.hex` (Tested and validated)

---

## ⚙️ Installation on the charging station (Raspberry Pi)

> [!CAUTION]
> **Electrical safety:** Physical manipulation of the Raspberry Pi or its microSD card inside the wallbox MUST be performed with the **mains power completely turned off (circuit breaker switched off)**.

> [!IMPORTANT]
> **Preliminary backup:** Before making any changes, always create a full raw backup (bit-for-bit clone image) of your official Legrand microSD card so that you can revert at any time.

There are **2 major versions of the official Legrand Communication Kit (059056)** depending on manufacturing date:
- **V1**: hardware shipped **before September 2025** (`V01.xx`, Raspbian 9 Stretch).
- **V2**: hardware shipped **from September 2025 onwards** or replaced by support (`V02.xx`, Raspbian 11 Bullseye).

These official kits can also be replaced at lower cost by a **[DIY communication kit](docs/KIT_COMMUNICATION_DIY.md)** built around a standard Raspberry Pi.

- **If you own a V1 kit:** you can follow **steps 1 to 3** below to enable SSH on the original Legrand OS and prepare for Green'Up Link installation. While this is not the recommended long-term approach (a clean, up-to-date Raspberry Pi OS 64-bit Lite image on a fresh microSD card is always a better solution), it allows quick testing without extra hardware.
- **If you own a V2 kit:** this method **is not compatible**, as Legrand added anti-SSH mechanisms (active removal and blocking at boot) that are more difficult to bypass.

👉 **In all other cases** (V2 kit with a fresh microSD card, DIY kit, or clean install on a dedicated SD card), **skip directly to [4. Installation of Green'Up Link](#4-installation-of-greenup-link)**.

### 1. Legrand kit initialization
Follow the **[official Legrand documentation](https://www.legrand.fr/pro/catalogue/kit-de-communication-ip-pour-bornes-greenup-premium-pour-vehicule-electrique#scroll-to:product-details--documentation-et-conseils-de-pose)** to initialize the Raspberry Pi on your local network.

*(If you do not own the official Legrand kit, see the [DIY Communication Kit Guide](docs/KIT_COMMUNICATION_DIY.md) to build an alternative communication hardware setup with a standard Raspberry Pi — powered either internally via a DC-DC converter or simply using a standard external power supply).*
   
### 2. Get SSH access (SD card modification)

The embedded Raspberry Pi 3 uses a standard installation, but SSH is closed and the default password was changed by Legrand:

1. Turn off power and retrieve the microSD card from the Raspberry Pi.
2. **Enable SSH**: Create an empty file named `ssh` (no extension) at the root of the `boot` partition.
3. **Reset password**:
   - On your PC (Linux or WSL), generate a password hash: `mkpasswd -m sha-512`
   - Open the main `rootfs` partition and edit `/etc/shadow`.
   - Replace the hash on the line starting with `pi:` with your generated hash.
4. Insert the SD card back into the Raspberry Pi and power on the station.
5. Connect via SSH: `ssh pi@<station_ip>` using your password (`pi` has sudo rights).

### 3. Securing SSH access
⚠️ **SECURITY NOTE:** The Raspberry Pi runs on an older OS. **NEVER** expose it directly to the public internet (no port forwarding on your router).

1. **Change the root password**:
   ```bash
   sudo passwd root
   ```
2. **Install your SSH public key**:
   ```bash
   # From your PC:
   ssh-copy-id pi@<station_ip>
   ```
3. Disable password authentication in `/etc/ssh/sshd_config` (`PasswordAuthentication no`, `PermitRootLogin no`), then reload ssh: `sudo systemctl reload ssh`.

### 4. Installation of Green'Up Link

#### GitHub Releases & Supported Architectures
Pre-compiled packages are available on the [GitHub Releases page](https://github.com/BolzaW/greenup-link/releases) (alongside standalone binaries and `SHA256SUMS.txt`):

| Release Package | Architecture | Target Systems |
| :--- | :--- | :--- |
| **`greenup-link-vX.Y.Z-armv7-legacy.zip`** | ARMv7 32-bit (`glibc 2.24`) | **Official Legrand V1 & V2 kits** and other **32-bit** Raspberry Pi OS systems |
| **`greenup-link-vX.Y.Z-aarch64.zip`** | AArch64 64-bit | **64-bit Raspberry Pi OS** (Pi Zero 2 W, Pi 3, Pi 4, Pi 5) and other 64-bit systems |

#### Option A: Quick 1-Liner (Automatic architecture detection & download)
If the Raspberry Pi has internet access, simply run the installation script directly:
```bash
ssh pi@<station_ip>
curl -sSL https://raw.githubusercontent.com/BolzaW/greenup-link/main/scripts/install.sh | sudo bash
```
> [!IMPORTANT]
> **Security best practice:** Running any script with elevated root privileges (`sudo`) should never be done blindly. We strongly encourage you to inspect the contents of [`scripts/install.sh`](scripts/install.sh) before executing it, so you can review the exact operations performed on your system.

> [!TIP]
> - The script automatically identifies the system architecture (`armv7` 32-bit legacy or `aarch64` 64-bit), queries the latest release on GitHub, downloads the matching standalone binary directly, and installs `greenup-link` into `/opt/greenup-link/`.
> - **To update:** Simply re-run the exact same 1-liner command at any time. The script detects your existing installation, downloads the latest release, and restarts the service automatically.

#### Option B: Offline / Manual Installation (Using Release ZIP)
If your charging station does not have direct internet access:
1. **Download the appropriate ZIP archive** from the [GitHub Releases page](https://github.com/BolzaW/greenup-link/releases) on your PC:
   - For official Legrand kit: `greenup-link-vX.Y.Z-armv7-legacy.zip`
   - For modern 64-bit Raspberry Pi OS: `greenup-link-vX.Y.Z-aarch64.zip`
2. **Transfer the archive to the Raspberry Pi** via SCP:
   ```bash
   scp greenup-link-v*.zip pi@<station_ip>:~/
   ```
3. **Connect via SSH, extract the archive, and run the installer**:
   ```bash
   ssh pi@<station_ip>
   unzip greenup-link-v*.zip
   chmod +x install.sh
   sudo ./install.sh
   ```
   *(Note: The archive already bundles `install.sh` and the pre-configured `greenup-link` binary. If `unzip` is not installed on the station, extract the archive on your PC and transfer the contents).*

#### Option C: Fully Manual Installation (Custom Setup)
If you prefer to deploy a standalone binary or self-compiled build manually without running `install.sh`, ready-to-use templates are provided in [`deploy/`](deploy/):
- [`deploy/greenup-link.service`](deploy/greenup-link.service) — Hardened `systemd` service unit template
- [`deploy/greenup.toml.example`](deploy/greenup.toml.example) — Configuration template
- [`deploy/README.md`](deploy/README.md) — Step-by-step manual setup guide

---

The automated installer performs all required setup steps:
- **Environment detection**: Automatically detects whether it is running on an official Legrand factory image or a clean/standard Raspberry Pi OS (e.g. DIY kit or reflashed SD card).
- **Legrand stack neutralization (if present)**: Stops legacy Apache Tomcat 9 and Java daemon, neutralizes `/etc/init.d/CommunicationArduinoRasp` (with `.old` backup), and neutralizes `/home/pi/Desktop/DeletAll.sh` (with `.old` backup). On a standard/clean OS, this step is automatically bypassed.
- **Dedicated system user & security**: Creates an unprivileged `greenup` system user in the `dialout` group (enabling direct `/dev/ttyUSB0` serial communication without root privileges) and `gpio` group if present.
- **Self-contained directory in `/opt`**: Packages all components (binary `greenup-link`, configuration `greenup.toml`, logs, and uninstaller) in a single isolated `/opt/greenup-link/` directory (`chmod 755`, system user `greenup`, configuration `greenup.toml` directly editable by the host user `pi`). No files are scattered across the system filesystem.
- **Uninstaller installation**: Deploys `uninstall.sh` into `/opt/greenup-link/uninstall.sh` for quick local rollback.
- **Hardened Systemd service**: Generates, enables, and immediately starts `/etc/systemd/system/greenup-link.service` running as `greenup` user with sandboxing directives (`ProtectSystem=full`, `ProtectHome=true`, `NoNewPrivileges=true`, `PrivateTmp=true`).

### 5. Managing the Service

- **Check service status**:
  ```bash
  sudo systemctl status greenup-link
  ```
- **Inspect live logs in console**:
  ```bash
  sudo journalctl -u greenup-link -f
  ```
- **Restart the service**:
  ```bash
  sudo systemctl restart greenup-link
  ```
- **Stop the service**:
  ```bash
  sudo systemctl stop greenup-link
  ```

### 6. Usage
- **Web GUI**: Open `http://<station_ip>:8080` in your browser. Includes interactive telemetry, charging controls (7A–32A), Linky TIC status, and real-time live console with SSE log streaming.
  <details>
  <summary>📸 <strong>Click to expand Web UI Screenshots (Dashboard, Sessions, Console, System)</strong></summary>

  | Live Dashboard | Session History & Power Curve |
  | :---: | :---: |
  | ![Live Dashboard](docs/images/ui-dashboard.webp) | ![Session History](docs/images/ui-session.webp) |

  | Live Debug Console | System & Hardware Settings |
  | :---: | :---: |
  | ![Live Console](docs/images/ui-consol.webp) | ![System & Hardware](docs/images/ui-system.webp) |

  </details>
- **Home Assistant Integration**: Follow the dedicated [Home Assistant Integration Guide](docs/HOME_ASSISTANT_INTEGRATION.md) for instant MQTT Auto-Discovery without manual YAML.
- **MQTT Integration**: Refer to the [Green'Up Link MQTT Guide](docs/GREENUP_LINK_MQTT.md) for published topics, command topics, and JSON payload schemas.
- **REST API**: Refer to the complete [REST API Documentation](docs/GREENUP_LINK_REST_API.md) to integrate with Home Assistant, Jeedom, Node-RED, or custom scripts.
- **EVCC Integration**: Refer to the [EVCC Integration Guide](docs/EVCC_INTEGRATION.md) for smart solar diversion charging via MQTT or HTTP REST.

### 7. Rollback & Uninstallation (Restoring Legrand software)

If you ever wish to revert to the factory Legrand software stack or uninstall Green'Up Link, an automated rollback script is provided.

- **Run locally from the station** (installed automatically with Green'Up Link):
  ```bash
  sudo /opt/greenup-link/uninstall.sh
  ```
- **Or run via online 1-liner**:
  ```bash
  curl -sSL https://raw.githubusercontent.com/BolzaW/greenup-link/main/scripts/uninstall.sh | sudo bash
  ```

The script interactively prompts you to choose between:
1. **Disable only (Keep files)**: Stops and removes `greenup-link.service`, preserving the `/opt/greenup-link/` directory and log files.
2. **Full purge**: Stops the service, removes the dedicated `greenup` system user, and permanently deletes `/opt/greenup-link/` leaving no traces behind.

In both cases, if the official Legrand software stack is present on the OS, the script automatically restores it:
- Restores `/etc/init.d/CommunicationArduinoRasp` from backup and re-enables it on boot.
- Restores `/home/pi/Desktop/DeletAll.sh` from backup and restores execution permissions.
- Re-enables and starts Apache Tomcat 9 and Java daemons.
*(On a clean/standard Raspberry Pi OS or DIY kit, this Legrand restoration step is automatically bypassed).*

> [!IMPORTANT]
> **Worst-Case Scenario Safeguard:** While the rollback script faithfully restores your system configuration, making a complete raw disk image backup of your original microSD card (using tools like *Win32DiskImager*, *Raspberry Pi Imager*, or `dd`) before any modification is strongly recommended to protect against worst-case scenarios (such as filesystem corruption or flash memory failure).

---

## 🛠️ Compiling the project (For developers)

The project is structured as a Cargo workspace and supports cross-compilation on Linux (or WSL Ubuntu) for both legacy 32-bit ARM (Debian Stretch) and modern 64-bit ARM (Raspberry Pi OS 64-bit):

```bash
# For modern 64-bit Raspberry Pi OS (Pi 3 / 4 / 5):
cargo build --release -p greenup-link --target aarch64-unknown-linux-gnu

# For legacy 32-bit Legrand image (glibc 2.24 / Debian Stretch):
cargo zigbuild --release -p greenup-link --target armv7-unknown-linux-gnueabihf.2.24
```

See [`builds/README.md`](builds/README.md) for quick build & release commands (`builds/release.sh` / `builds/release.ps1`), or the [Compilation Environment Guide](docs/ENV_COMPILATION_AARCH64_ARM7.md) for full toolchain setup.

---

## ❓ Frequently Asked Questions (FAQ)

<details>
<summary><strong>1. Do I strictly need the official Legrand Communication Kit (059056)?</strong></summary>

**No.** If your station does not have the official kit, you can easily build your own using a standard Raspberry Pi (Pi Zero 2 W, Pi 3, Pi 4, etc.) running official 64-bit Raspberry Pi OS Lite, connected to the motherboard via an internal USB cable.

Powering the Raspberry Pi can be achieved in two ways:
- **Internally:** using a small waterproof DC-DC buck converter (12V/24V to 5V) plugged into the station's auxiliary Molex connector (just like the official kit).
- **Externally (simplified alternative):** using a standard Raspberry Pi USB power supply (micro-USB or USB-C) routed into the enclosure through one of the waterproof cable entries / glands (*presse-étoupe*) located under the chassis (assuming an AC mains wall outlet or extension cord is nearby).

See our step-by-step [DIY Communication Kit Guide](docs/KIT_COMMUNICATION_DIY.md) with parts list, wiring, and assembly instructions.
</details>

<details>
<summary><strong>2. Does Green'Up Link replace the Legrand mobile apps (EV Charge / EV Charge Light)?</strong></summary>

**No.** Legrand's mobile apps communicate directly with the charging station's power board over Bluetooth Low Energy (BLE). Green'Up Link replaces the IP network kit (Ethernet/Wi-Fi). If you currently control your station solely with the mobile app and do not have an IP kit, you will need a communication board (official or DIY) to run Green'Up Link. A full reverse-engineering of the native Bluetooth protocol has been conducted (see [Bluetooth Protocol Documentation](docs/PROTOCOL_BLE.md)), but Green'Up Link focuses on the internal USB serial bus for continuous, reliable, and latency-free local supervision.
</details>

<details>
<summary><strong>3. Is there any risk to the electrical safety of my station or vehicle?</strong></summary>

**The software was designed and engineered to minimize risks as much as possible**, but **zero risk does not exist** and the project remains actively evolving:
- **Hardware protective architecture:** Green'Up Link only replaces the communication layer running on the Raspberry Pi. The station retains 100% of its native electrical safety features, physical contactors, differential trip protections, ground monitoring, and autonomous state machine through its internal ATmega2560 microcontroller. Green'Up Link only transmits logical current setpoints (7A–32A) and reads telemetry frames over the internal USB serial link.
- **User responsibility:** Not every subtle edge case or undocumented behavior of the proprietary firmware is known or mapped. Installing and operating Green'Up Link is done under your own discretion and responsibility (see the electrical safety disclaimer at the top of this documentation).
</details>

<details>
<summary><strong>4. Can I revert to the factory Legrand software?</strong></summary>

**Yes.** An automated rollback script is provided:
```bash
sudo /opt/greenup-link/uninstall.sh
```
It restores the original Legrand startup scripts, un-neutralizes emergency scripts, re-enables Apache Tomcat 9 and Java daemons, and gives you the option to keep or delete Green'Up Link files.

*Safeguard tip:* In addition to the script, taking a full raw image backup of your microSD card before starting is strongly advised to guard against worst-case scenarios.
</details>

<details>
<summary><strong>5. Is my three-phase or domestic Schuko socket station supported?</strong></summary>

**Yes, support is theoretically implemented in Green'Up Link, but it remains experimental and untested on physical hardware.**  
The charging station always operates nominally in local autonomous mode (governed by the native ATmega2560 power board). Green'Up Link now includes logic to manage the domestic Schuko socket and three-phase telemetry based on reverse-engineered firmware specifications, but the author does not own these models to physically validate them.  
If you own a three-phase or Schuko-equipped model, please test and report any issues or serial logs to help us stabilize support (see [Call for Testers](#-call-for-testers--contributions)).
</details>

<details>
<summary><strong>6. How do I integrate Green'Up Link into Home Assistant or EVCC?</strong></summary>

- **Home Assistant:** Follow the dedicated [Home Assistant Integration Guide](docs/HOME_ASSISTANT_INTEGRATION.md) for native MQTT Auto-Discovery with zero YAML setup (or use the [REST API](docs/GREENUP_LINK_REST_API.md)).
- **EVCC:** Follow the dedicated [EVCC Integration Guide](docs/EVCC_INTEGRATION.md) for dynamic solar diversion charging via MQTT or HTTP REST.
</details>

<details>
<summary><strong>7. Why replace the official Legrand software?</strong></summary>

While the Green'Up Premium hardware is solid and reliable, its factory software stack shows its age: built on Debian 9 Stretch, Apache Tomcat 9, and legacy Java, it lacks responsiveness, is no longer maintained, and remains closed to modern home automation ecosystems. Green'Up Link provides a lightweight, secure, and ultra-responsive alternative written in Rust with zero external dependencies to unlock the full potential of your charging station.
</details>

---

## 🚀 Future Features

> [!NOTE]
> None of the features listed below are promised, guaranteed, or bound to a fixed release schedule. Their development will depend on several factors, including available personal time, technical feasibility, and architectural coherence with the rest of the software.  
> However, community feedback is always welcome: feel free to suggest new ideas or feature requests via GitHub Issues, which will be reviewed on a case-by-case basis!

Potential ideas and exploration tracks for future releases (aligned with Green'Up Link's core philosophy as a lightweight bridge between the hardware board and home automation — leaving **solar regulation & scheduling** to **Home Assistant / EVCC**, and **OCPP / pro features** to **[`greenup-everest`](https://github.com/BolzaW/greenup-everest)**):
- **External Supervisor Fail-Safe**: Optional dead-man switch (`external_control_timeout_secs`) to fall back to a safe current (e.g. `6 A`) or re-enable ATmega Linky TIC load shedding (`TICMode:1`) if an external EMS (EVCC / Home Assistant) stops responding during an active charge.
- **Event-Driven Telemetry & HA Resilience**: Push updates via SSE (`/api/status/stream`) to reduce polling overhead, plus Home Assistant birth message handling (`homeassistant/status`) for automatic discovery recovery.
- **Embedded Health & Diagnostics**: Raspberry Pi thermal/under-voltage monitoring (`Pi CPU Temp`, power supply health) and one-click anonymized diagnostic bundles for hardware testers.
- **Per-Tariff Session Breakdown**: Energy breakdown per Linky tariff label (`HC` / `HP` / Tempo) in session summaries, without duplicating full pricing logic.
- **Exploratory Power Board Research**: Ongoing research on ATmega2560 firmware capabilities and real-world validation on three-phase, Schuko, and dual-point models.

---

## 🧩 Ecosystem

- **`greenup-link`** *(this repo)*: Lightweight Raspberry Pi home-automation gateway (REST API, Web UI, MQTT, EVCC, Home Assistant). It is fully independent and works out-of-the-box with official Legrand ATmega2560 firmwares (`V01.X.X`).
- **[`greenup-everest`](https://github.com/BolzaW/greenup-everest)**: Alternative open-source project built on **EVerest** that targets the **stock** ATmega2560 firmware for **professional / condominium / commercial** use cases — **OCPP 1.6J / 2.0.1**, **RFID badge readers**, **RS485 Modbus MID energy metering**, and **Dynamic Load Management (DLM)**. In short, everything intentionally kept out of scope in `greenup-link`.
- **[`greenup-flash`](https://github.com/BolzaW/greenup-flash)**: Safe backup, zero-proprietary-bytes patching, and flashing utility for the ATmega2560 power board. It is the **officially supported and recommended tool** by this project to flash custom firmware versions safely.

> [!NOTE]
> **About `greenup-flash` & Custom Firmware (`V00.X.X`):** `greenup-flash` is **entirely optional**. However, if you choose to flash a community-patched custom firmware (`V00.X.X`) to unlock **TIC Standard (9600 bps)**, **6.0 A PWM floor**, **`0.1 A` current setpoints**, **`TICMode`**, **`TICInfo?`**, and *(on `V00.11.92+`)* **ATmega EEPROM lifetime counters (`SessionCount?` / `TotalEnergy?`)** & **30 s TIC signal-loss expiration**, Green'Up Link natively supports it with version-aware capability gating when `[station] custom_firmware = true` is enabled in `greenup.toml` (see [Custom Firmware Serial Protocol](docs/CUSTOM_FIRMWARE_SERIAL_PROTOCOL.md)).

---

## 🤝 Call for Testers & Contributions

I am actively seeking testers who own different hardware configurations of the Legrand Green'up Premium range (e.g. wallboxes equipped with a domestic Schuko socket, three-phase models, dual charge points, or different PCB / firmware revisions).

The goal is to collect serial communication logs to understand how these variants behave and extend Green'Up Link to support the entire range.

If you have one of these models and would like to help test or share logs, please feel free to:
- Open a **[GitHub Issue](https://github.com/BolzaW/greenup-link/issues)**
- Or reach out directly by email: **[bolzaw.dev@gmail.com](mailto:bolzaw.dev@gmail.com)**
