// Configuration & System Panel module
// Handles runtime settings: Bluetooth (BLE) toggle, TIC detection test, Serial Init/Reset, Client API Token, and specs display.

function updateClientTokenBadge() {
    const badge = document.getElementById('cfgTokenStatusBadge');
    if (!badge) return;

    const token = typeof getApiToken === 'function' ? getApiToken() : '';

    if (window.isAuthRequired) {
        if (window.isAuthenticated) {
            badge.className = 'sys-badge sys-badge-emerald';
            badge.innerText = (typeof t === 'function' ? t('system.token_status_auth') : 'Authenticated') || 'Authenticated';
        } else if (token) {
            badge.className = 'sys-badge sys-badge-rose';
            badge.innerText = (typeof t === 'function' ? t('system.token_status_unauth') : 'Not authenticated') || 'Not authenticated';
        } else if (window.isKioskMode) {
            badge.className = 'sys-badge sys-badge-sky';
            badge.innerText = (typeof t === 'function' ? t('system.token_status_kiosk') : 'Mode Kiosk') || 'Mode Kiosk';
        } else {
            badge.className = 'sys-badge sys-badge-amber';
            badge.innerText = (typeof t === 'function' ? t('system.token_status_missing') : 'Token manquant') || 'Token manquant';
        }
    } else {
        badge.className = 'sys-badge sys-badge-rose';
        badge.innerText = (typeof t === 'function' ? t('system.token_status_no_auth') : "Open access (no auth)") || "Open access (no auth)";
    }
}

function toggleTokenVisibility() {
    const input = document.getElementById('cfgClientToken');
    const iconEye = document.getElementById('iconEye');
    const iconEyeSlash = document.getElementById('iconEyeSlash');
    if (!input) return;

    if (input.type === 'password') {
        input.type = 'text';
        if (iconEye) iconEye.classList.add('hidden');
        if (iconEyeSlash) iconEyeSlash.classList.remove('hidden');
    } else {
        input.type = 'password';
        if (iconEye) iconEye.classList.remove('hidden');
        if (iconEyeSlash) iconEyeSlash.classList.add('hidden');
    }
}

async function copyClientToken() {
    const input = document.getElementById('cfgClientToken');
    const token = input ? input.value : (typeof getApiToken === 'function' ? getApiToken() : '');
    if (!token) return;

    const iconCopy = document.getElementById('iconTokenCopy');
    const iconCheck = document.getElementById('iconTokenCopyCheck');
    const feedback = document.getElementById('cfgTokenFeedback');
    let copiedMsg = null;

    try {
        if (navigator.clipboard && navigator.clipboard.writeText) {
            await navigator.clipboard.writeText(token);
        } else if (input) {
            const prevType = input.type;
            input.type = 'text';
            input.select();
            document.execCommand('copy');
            input.type = prevType;
        }

        if (iconCopy) iconCopy.classList.add('hidden');
        if (iconCheck) iconCheck.classList.remove('hidden');
        if (feedback) {
            copiedMsg = (typeof t === 'function' ? t('system.token_copied') : 'Key copied to clipboard!') || 'Key copied!';
            feedback.innerText = copiedMsg;
            feedback.className = 'sys-feedback sys-feedback-ok';
        }
        setTimeout(() => {
            if (iconCopy) iconCopy.classList.remove('hidden');
            if (iconCheck) iconCheck.classList.add('hidden');
            if (feedback && feedback.innerText === copiedMsg) {
                feedback.innerText = '';
                feedback.className = 'sys-feedback';
            }
        }, 1500);
    } catch (e) {
        console.warn('Clipboard write failed:', e);
        if (input) {
            const prevType = input.type;
            input.type = 'text';
            input.select();
            document.execCommand('copy');
            input.type = prevType;
        }
    }
}

async function saveClientToken() {
    const input = document.getElementById('cfgClientToken');
    const feedback = document.getElementById('cfgTokenFeedback');
    const candidate = input ? input.value.trim() : '';

    if (typeof setApiToken === 'function') {
        setApiToken(candidate);
    }

    try {
        const headers = candidate ? { 'Authorization': `Bearer ${candidate}` } : {};
        const res = await fetch('/api/auth/status', { headers });
        const status = await res.json();

        window.isAuthRequired = !!status.auth_required;
        window.isAuthenticated = !!status.authenticated;
        window.isKioskMode = !!status.kiosk_mode;
        if (typeof updateLogoutButton === 'function') updateLogoutButton();
        updateClientTokenBadge();
        updateSystemModesUi(window.isSnifferMode, window.isKioskMode);

        if (status.auth_required && !status.authenticated) {
            if (feedback) {
                feedback.innerText = (typeof t === 'function' ? t('system.token_invalid') : 'API key rejected by the server') || 'API key rejected by the server';
                feedback.className = 'sys-feedback sys-feedback-error';
            }
        } else if (status.auth_required && status.authenticated) {
            if (feedback) {
                feedback.innerText = (typeof t === 'function' ? t('system.token_saved_valid') : 'API key saved & validated') || 'API key saved & validated';
                feedback.className = 'sys-feedback sys-feedback-ok';
            }
            if (typeof hideAuthModal === 'function') hideAuthModal();
            if (typeof onAuthenticatedStart === 'function') {
                await onAuthenticatedStart();
            }
            if (typeof loadConfigData === 'function') {
                await loadConfigData();
            }
        } else {
            if (feedback) {
                feedback.innerText = (typeof t === 'function' ? t('system.token_saved_local') : 'Key saved locally') || 'Key saved locally';
                feedback.className = 'sys-feedback sys-feedback-info';
            }
        }
    } catch (err) {
        console.error('Save token verification error:', err);
        if (feedback) {
            feedback.innerText = (typeof t === 'function' ? t('system.token_saved_local') : 'Key saved locally') || 'Key saved locally';
            feedback.className = 'sys-feedback sys-feedback-info';
        }
        updateClientTokenBadge();
    } finally {
        if (feedback) {
            setTimeout(() => {
                feedback.innerText = '';
            }, 4000);
        }
    }
}

async function clearClientToken() {
    const input = document.getElementById('cfgClientToken');
    const feedback = document.getElementById('cfgTokenFeedback');
    if (input) input.value = '';

    if (typeof setApiToken === 'function') {
        setApiToken('');
    }
    if (typeof stopTelemetryPolling === 'function') {
        stopTelemetryPolling();
    }

    try {
        const res = await fetch('/api/auth/status');
        const status = await res.json();
        window.isAuthRequired = !!status.auth_required;
        window.isAuthenticated = !!status.authenticated;
        window.isKioskMode = !!status.kiosk_mode;
        if (typeof updateLogoutButton === 'function') updateLogoutButton();
    } catch (_) {}

    updateClientTokenBadge();
    updateSystemModesUi(window.isSnifferMode, window.isKioskMode);

    if (feedback) {
        feedback.innerText = (typeof t === 'function' ? t('system.token_cleared') : 'Key cleared from browser') || 'Key cleared from browser';
        feedback.className = 'sys-feedback sys-feedback-warn';
        setTimeout(() => { feedback.innerText = ''; }, 3000);
    }
}

async function loadConfigData() {
    if (!window.canReadData || !window.canReadData()) return;

    try {
        // Sync hardware / BLE state from /api/station
        if (typeof fetchInfo === 'function') {
            await fetchInfo();
        }

        // Display current HTTP interface from browser location
        const bindElem = document.getElementById('cfgHttpBind');
        if (bindElem) {
            bindElem.innerText = window.location.host || '0.0.0.0:8080';
        }

        // Display app version if available
        const appVerElem = document.getElementById('cfgAppVersion');
        if (appVerElem && window.linkVersion) {
            appVerElem.innerText = `v${window.linkVersion}`;
        }

        // Display serial port and baudrate from telemetry if available
        if (window.lastTelemetry && window.lastTelemetry.serial) {
            const portElem = document.getElementById('cfgSerialPort');
            if (portElem && window.lastTelemetry.serial.port) {
                portElem.innerText = window.lastTelemetry.serial.port;
            }
            const baudElem = document.getElementById('cfgBaudRate');
            if (baudElem && window.lastTelemetry.serial.baud_rate) {
                baudElem.innerText = `${window.lastTelemetry.serial.baud_rate} bauds`;
            }
        }

        // Populate client API token input & status badge
        const tokenInput = document.getElementById('cfgClientToken');
        if (tokenInput && typeof getApiToken === 'function') {
            tokenInput.value = getApiToken();
        }
        updateClientTokenBadge();
        updateSystemModesUi(window.isSnifferMode, window.isKioskMode);

    } catch (e) {
        console.warn('Failed to refresh config panel info:', e);
    }
}

async function refreshTicFromConfig() {
    if (window.isAuthRequired && !window.isAuthenticated) {
        if (typeof showAuthModal === 'function') showAuthModal(false);
        return;
    }
    const feedback = document.getElementById('cfgTicFeedback');
    const btn = document.getElementById('btnRefreshTicConfig');
    const icon = document.getElementById('iconRefreshTic');

    if (window.stationHasTic === false) {
        if (feedback) {
            feedback.innerText = (typeof t === 'function' ? t('system.tic_not_supported') : "TIC feature not available on this station model.");
            feedback.className = 'sys-feedback sys-feedback-warn';
            setTimeout(() => { feedback.innerText = ''; }, 4000);
        }
        return;
    }

    if (!window.customFirmwareActive && lastReportedState && lastReportedState !== 'A') {
        if (feedback) {
            feedback.innerText = (typeof t === 'function' ? t('alert.tic_refresh_state_a') : "The station must be in state A (Free) to start TIC detection.") || "The station must be in state A (Free) to start TIC detection.";
            feedback.className = 'sys-feedback sys-feedback-error';
            setTimeout(() => { feedback.innerText = ''; }, 4000);
        }
        return;
    }

    if (btn) btn.disabled = true;
    if (icon) icon.classList.add('animate-spin');

    try {
        if (feedback) {
            feedback.innerText = '';
            feedback.className = 'sys-feedback';
        }
        if (typeof updateLinky === 'function') {
            updateLinky('detecting');
        } else if (typeof updateTicSpeedBadge === 'function') {
            updateTicSpeedBadge('detecting');
        }
        const sideQuery = window.currentSide ? `?side=${window.currentSide}` : '';
        const res = await apiFetch(`/api/tic/refresh${sideQuery}`, { method: 'POST' });
        if (!res.ok) {
            const errData = await res.json().catch(() => ({}));
            throw new Error(errData.error || ('HTTP ' + res.status));
        }
        if (typeof fetchTelemetry === 'function') {
            fetchTelemetry();
        }
    } catch (err) {
        console.error('TIC refresh error:', err);
        if (typeof updateTicSpeedBadge === 'function') {
            updateTicSpeedBadge(lastReportedTicMode);
        }
        if (feedback) {
            feedback.innerText = (typeof t === 'function' ? t('alert.error') : 'Error: ') + (err.message || err);
            feedback.className = 'sys-feedback sys-feedback-error';
        }
    } finally {
        if (icon) icon.classList.remove('animate-spin');
        if (btn && window.stationHasTic !== false) btn.disabled = false;
    }
}

async function handleSerialInit() {
    if (window.isAuthRequired && !window.isAuthenticated) {
        if (typeof showAuthModal === 'function') showAuthModal(false);
        return;
    }
    const btn = document.getElementById('btnSerialInit');
    const icon = document.getElementById('iconSerialInit');
    const feedback = document.getElementById('serialActionFeedback');

    if (btn) btn.disabled = true;
    if (icon) icon.classList.add('animate-spin');
    if (feedback) {
        feedback.innerText = (typeof t === 'function' ? t('system.init_sent') : "Initialization sequence sent...") || "Initialization sequence sent...";
        feedback.className = 'sys-feedback sys-feedback-info animate-pulse';
    }

    try {
        const sideQuery = window.currentSide ? `?side=${window.currentSide}` : '';
        const res = await apiFetch(`/api/init${sideQuery}`, { method: 'POST' });
        if (!res.ok) {
            const errData = await res.json().catch(() => ({}));
            throw new Error(errData.error || errData.message || ('HTTP ' + res.status));
        }
        if (feedback) {
            feedback.innerText = (typeof t === 'function' ? t('system.init_success') : "Initialization completed successfully") || "Initialization completed successfully";
            feedback.className = 'sys-feedback sys-feedback-ok';
        }
    } catch (err) {
        console.error('Serial init error:', err);
        if (feedback) {
            feedback.innerText = (typeof t === 'function' ? t('alert.error') : 'Error: ') + (err.message || err);
            feedback.className = 'sys-feedback sys-feedback-error';
        }
    } finally {
        if (icon) icon.classList.remove('animate-spin');
        if (btn) btn.disabled = false;
        if (feedback) {
            setTimeout(() => {
                feedback.innerText = '';
            }, 4000);
        }
    }
}

async function handleSerialReset() {
    if (window.isAuthRequired && !window.isAuthenticated) {
        if (typeof showAuthModal === 'function') showAuthModal(false);
        return;
    }
    const btn = document.getElementById('btnSerialReset');
    const icon = document.getElementById('iconSerialReset');
    const feedback = document.getElementById('serialActionFeedback');

    if (btn) btn.disabled = true;
    if (icon) icon.classList.add('animate-spin');
    if (feedback) {
        feedback.innerText = (typeof t === 'function' ? t('system.reset_sent') : "Reboot command sent...") || "Reboot command sent...";
        feedback.className = 'sys-feedback sys-feedback-warn animate-pulse';
    }

    try {
        const sideQuery = window.currentSide ? `?side=${window.currentSide}` : '';
        const res = await apiFetch(`/api/reset${sideQuery}`, { method: 'POST' });
        if (!res.ok) {
            const errData = await res.json().catch(() => ({}));
            throw new Error(errData.error || errData.message || ('HTTP ' + res.status));
        }
        if (feedback) {
            feedback.innerText = (typeof t === 'function' ? t('system.reset_success') : "Reboot requested successfully") || "Reboot requested successfully";
            feedback.className = 'sys-feedback sys-feedback-ok';
        }
    } catch (err) {
        console.error('Serial reset error:', err);
        if (feedback) {
            feedback.innerText = (typeof t === 'function' ? t('alert.error') : 'Error: ') + (err.message || err);
            feedback.className = 'sys-feedback sys-feedback-error';
        }
    } finally {
        if (icon) icon.classList.remove('animate-spin');
        if (btn) btn.disabled = false;
        if (feedback) {
            setTimeout(() => {
                feedback.innerText = '';
            }, 4000);
        }
    }
}

let configDomListenersAttached = false;

function initConfig() {
    if (configDomListenersAttached) return;
    configDomListenersAttached = true;

    const btnTic = document.getElementById('btnRefreshTicConfig');
    if (btnTic) btnTic.addEventListener('click', refreshTicFromConfig);

    const btnInit = document.getElementById('btnSerialInit');
    if (btnInit) btnInit.addEventListener('click', handleSerialInit);

    const btnReset = document.getElementById('btnSerialReset');
    if (btnReset) btnReset.addEventListener('click', handleSerialReset);

    const btnToggleEye = document.getElementById('btnToggleTokenVisibility');
    if (btnToggleEye) btnToggleEye.addEventListener('click', toggleTokenVisibility);

    const btnCopyToken = document.getElementById('btnCopyClientToken');
    if (btnCopyToken) btnCopyToken.addEventListener('click', copyClientToken);

    const btnSaveToken = document.getElementById('btnSaveClientToken');
    if (btnSaveToken) btnSaveToken.addEventListener('click', saveClientToken);

    const btnClearToken = document.getElementById('btnClearClientToken');
    if (btnClearToken) btnClearToken.addEventListener('click', clearClientToken);

    const tokenInput = document.getElementById('cfgClientToken');
    if (tokenInput) {
        tokenInput.addEventListener('keydown', (e) => {
            if (e.key === 'Enter') {
                e.preventDefault();
                saveClientToken();
            }
        });
    }
}

function updateSystemModesUi(snifferMode, kioskMode) {
    if (typeof snifferMode === 'boolean') {
        window.isSnifferMode = snifferMode;
    }
    if (typeof kioskMode === 'boolean') {
        window.isKioskMode = kioskMode;
    }

    const isSniffer = !!window.isSnifferMode;
    const isKiosk = !!window.isKioskMode;

    // 1. Sniffer Mode badge in System tab
    const snifferBadge = document.getElementById('cfgSnifferModeBadge');
    if (snifferBadge) {
        if (isSniffer) {
            snifferBadge.className = 'sys-badge sys-badge-amber';
            snifferBadge.innerText = (typeof t === 'function' ? t('system.mode_enabled') : 'Enabled') || 'Enabled';
        } else {
            snifferBadge.className = 'sys-badge sys-badge-muted';
            snifferBadge.innerText = (typeof t === 'function' ? t('system.mode_disabled') : 'Disabled') || 'Disabled';
        }
    }

    // 2. Kiosk Mode badge in System tab
    const kioskBadge = document.getElementById('cfgKioskModeBadge');
    if (kioskBadge) {
        if (isKiosk) {
            kioskBadge.className = 'sys-badge sys-badge-sky';
            kioskBadge.innerText = (typeof t === 'function' ? t('system.mode_enabled') : 'Enabled') || 'Enabled';
        } else {
            kioskBadge.className = 'sys-badge sys-badge-muted';
            kioskBadge.innerText = (typeof t === 'function' ? t('system.mode_disabled') : 'Disabled') || 'Disabled';
        }
    }

    // 3. Controls Panel Banner
    const localBanner = document.getElementById('localModeBanner');
    if (localBanner) {
        if (isSniffer) {
            localBanner.classList.remove('hidden');
        } else {
            localBanner.classList.add('hidden');
        }
    }

    // 4. Lock/Unlock controls in Controls panel & System actions when Sniffer mode is active
    if (typeof updateControlsForMode === 'function') {
        updateControlsForMode(isSniffer);
    }
}
