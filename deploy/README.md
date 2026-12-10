# Manual Deployment Templates

This directory provides ready-to-use templates for users who prefer a **manual installation** (e.g., deploying a standalone binary, compiling from source, or integrating with custom Linux setups) instead of using [`scripts/install.sh`](../scripts/install.sh).

## Contents

- **[`greenup-link.service`](greenup-link.service)**: Hardened `systemd` service unit template.
- **[`greenup.toml.example`](greenup.toml.example)**: Fully documented configuration file template.

---

## Manual Installation Steps (Linux / Raspberry Pi)

> **Note:** If you are replacing the official Legrand factory software stack on the original SD card, [`scripts/install.sh`](../scripts/install.sh) is still recommended because it also handles backing up and disabling Legrand's legacy Tomcat 9 / Java services.

1. **Create the dedicated system user & directory:**
   ```bash
   sudo useradd --system --no-create-home --home-dir /opt/greenup-link --shell /usr/sbin/nologin greenup
   sudo usermod -a -G dialout greenup
   sudo mkdir -p /opt/greenup-link/logs /opt/greenup-link/sessions
   ```

2. **Install the binary & configuration:**
   ```bash
   sudo cp greenup-link /opt/greenup-link/greenup-link
   sudo chmod 755 /opt/greenup-link/greenup-link

   sudo cp deploy/greenup.toml.example /opt/greenup-link/greenup.toml
   sudo nano /opt/greenup-link/greenup.toml
   ```

3. **Set ownership & permissions:**
   ```bash
   sudo chown -R greenup:greenup /opt/greenup-link
   sudo chmod 664 /opt/greenup-link/greenup.toml
   ```

4. **Install and start the `systemd` service:**
   ```bash
   sudo cp deploy/greenup-link.service /etc/systemd/system/greenup-link.service
   sudo systemctl daemon-reload
   sudo systemctl enable --now greenup-link.service
   ```

5. **Verify status & logs:**
   ```bash
   sudo systemctl status greenup-link
   sudo journalctl -u greenup-link -f
   ```
