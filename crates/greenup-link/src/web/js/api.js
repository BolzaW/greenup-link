// REST API calls and authentication management for the Green'Up Link backend.

window.isAuthResolved = false;
window.isAuthRequired = false;
window.isAuthenticated = false;
window.isKioskMode = false;
window.isSnifferMode = false;
window.canReadData = function() {
    return window.isAuthResolved && (!window.isAuthRequired || window.isAuthenticated || window.isKioskMode);
};
window.isDualStation = false;
window.currentSide = 1;
window.boardInfoComplete = false;
window.lastTelemetry = null;
let consoleInitialized = false;
let sessionsInitialized = false;
let configInitialized = false;
let telemetryTimer = null;
let isOfflineReconnecting = false;
let isProbingReconnection = false;
let offlineProbeTimer = null;
let telemetryRequestSeq = 0;
let lastSuccessfulTelemetrySeq = 0;

function startTelemetryPolling() {
    if (telemetryTimer) clearInterval(telemetryTimer);
    telemetryTimer = setInterval(fetchTelemetry, 2000);
}

function stopTelemetryPolling() {
    if (telemetryTimer) {
        clearInterval(telemetryTimer);
        telemetryTimer = null;
    }
}

function clearOfflineReconnection() {
    if (offlineProbeTimer) {
        clearInterval(offlineProbeTimer);
        offlineProbeTimer = null;
    }
    isOfflineReconnecting = false;
}

function handleServerOffline() {
    if (isOfflineReconnecting) return;
    isOfflineReconnecting = true;
    stopTelemetryPolling();
    if (typeof stopLogStream === 'function') {
        stopLogStream();
    }

    // Invalidate cached visual state so the next updateVisuals() restores lblState
    // even when the charger state has not changed while offline.
    window.lastVisualState = undefined;

    const lblState = document.getElementById('lblState');
    if (lblState) {
        lblState.innerText = typeof t === 'function' ? t('state.offline', 'Offline') : 'Offline';
        lblState.classList.remove('text-slate-300');
        lblState.classList.add('text-rose-500');
    }

    if (offlineProbeTimer) clearInterval(offlineProbeTimer);
    offlineProbeTimer = setInterval(probeServerReconnection, 2500);
}

async function probeServerReconnection() {
    if (isProbingReconnection) return;
    isProbingReconnection = true;
    try {
        const token = getApiToken();
        const headers = token ? { 'Authorization': `Bearer ${token}` } : {};
        const res = await fetch('/api/auth/status', { headers });
        if (!res.ok) return;
        const status = await res.json();

        // Server is reachable again!
        clearOfflineReconnection();

        window.isAuthResolved = true;
        window.isAuthRequired = !!status.auth_required;
        window.isAuthenticated = !!status.authenticated;
        window.isKioskMode = !!status.kiosk_mode;
        updateLogoutButton();
        if (typeof updateSystemModesUi === 'function') {
            updateSystemModesUi(window.isSnifferMode, window.isKioskMode);
        }

        if (window.isAuthRequired && !window.isAuthenticated && !window.isKioskMode) {
            handleUnauthorized();
        } else {
            hideAuthModal();
            await onAuthenticatedStart();
        }
    } catch (_) {
        // Server still unreachable, retry on next interval
    } finally {
        isProbingReconnection = false;
    }
}
window.handleServerOffline = handleServerOffline;

function switchChargePoint(side) {
    if (window.currentSide === side) return;
    window.currentSide = side;

    const btn1 = document.getElementById('btnSide1');
    const btn2 = document.getElementById('btnSide2');
    if (btn1 && btn2) {
        if (side === 1) {
            btn1.classList.add('active');
            btn2.classList.remove('active');
        } else {
            btn2.classList.add('active');
            btn1.classList.remove('active');
        }
    }

    fetchInfo();
    fetchTelemetry();
    if (typeof loadSessionsData === 'function') {
        loadSessionsData();
    }
}

function getApiToken() {
    return localStorage.getItem('greenup_api_token') || '';
}

function setApiToken(token) {
    if (token) {
        localStorage.setItem('greenup_api_token', token);
    } else {
        localStorage.removeItem('greenup_api_token');
    }
}

function buildAuthUrl(url) {
    const token = getApiToken();
    if (!token) return url;
    const sep = url.includes('?') ? '&' : '?';
    return `${url}${sep}token=${encodeURIComponent(token)}`;
}

async function apiFetch(url, options = {}) {
    const isMutation = options.method && options.method.toUpperCase() !== 'GET';
    const isLogsExport = url.includes('/api/logs/export');
    const isProtected = isMutation || isLogsExport;

    // If auth state is not yet resolved, or if client is not authenticated in strict mode,
    // or attempting a protected mutating action in kiosk mode without token, prevent outgoing call.
    if (!window.isAuthResolved) {
        if (!url.includes('/api/auth/status')) {
            return new Response(JSON.stringify({ error: 'Unauthorized: valid API token required' }), {
                status: 401,
                headers: { 'Content-Type': 'application/json' }
            });
        }
    } else if (window.isAuthRequired && !window.isAuthenticated) {
        if (!window.isKioskMode || isProtected) {
            if (!url.includes('/api/auth/status')) {
                return new Response(JSON.stringify({ error: 'Unauthorized: valid API token required' }), {
                    status: 401,
                    headers: { 'Content-Type': 'application/json' }
                });
            }
        }
    }

    const token = getApiToken();
    const headers = Object.assign({}, options.headers || {});
    if (token) {
        headers['Authorization'] = `Bearer ${token}`;
    }
    const response = await fetch(url, Object.assign({}, options, { headers }));
    if (response.status === 401) {
        handleUnauthorized();
    } else if (response.status === 503) {
        try {
            const errData = await response.clone().json();
            if (errData && errData.error) {
                alert(errData.error);
            }
        } catch (_) {}
    }
    return response;
}

function handleUnauthorized() {
    window.isAuthenticated = false;
    if (!window.isKioskMode) {
        stopTelemetryPolling();
        if (typeof stopLogStream === 'function') {
            stopLogStream();
        }
    }
    updateLogoutButton();
    showAuthModal(false);
}

function showAuthModal(showError = false) {
    const modal = document.getElementById('authModal');
    const errMsg = document.getElementById('authErrorMsg');
    const input = document.getElementById('authTokenInput');
    const btnCancel = document.getElementById('btnAuthCancel');
    if (modal) modal.classList.remove('hidden');
    if (errMsg) {
        if (showError) errMsg.classList.remove('hidden');
        else errMsg.classList.add('hidden');
    }
    if (btnCancel) {
        if (window.isKioskMode) {
            btnCancel.classList.remove('hidden');
        } else {
            btnCancel.classList.add('hidden');
        }
    }
    if (input) {
        setTimeout(() => input.focus(), 50);
    }
}

function hideAuthModal() {
    const modal = document.getElementById('authModal');
    const errMsg = document.getElementById('authErrorMsg');
    if (modal) modal.classList.add('hidden');
    if (errMsg) errMsg.classList.add('hidden');
}

function updateLogoutButton() {
    const btn = document.getElementById('btnLogout');
    const iconLockClosed = document.getElementById('iconLockClosed');
    const iconLockOpen = document.getElementById('iconLockOpen');
    if (!btn) return;

    btn.classList.remove('hidden');

    if (!window.isAuthRequired) {
        // 🔓 Mode Open LAN: open padlock in amber/orange
        btn.className = 'header-auth-btn auth-open';
        btn.title = (typeof t === 'function' ? t('auth.open_lan_tooltip') : "Open access (LAN): REST APIs are not password-protected.") || "Open access (LAN): REST APIs are not password-protected.";
        if (iconLockClosed) iconLockClosed.classList.add('hidden');
        if (iconLockOpen) iconLockOpen.classList.remove('hidden');
    } else if (window.isAuthenticated) {
        // 🔒 Mode Authenticated: closed padlock in emerald
        btn.className = 'header-auth-btn auth-locked-ok';
        btn.title = (typeof t === 'function' ? t('auth.logout_title') : "Authenticated session (click to lock)") || "Authenticated session (click to lock)";
        if (iconLockClosed) iconLockClosed.classList.remove('hidden');
        if (iconLockOpen) iconLockOpen.classList.add('hidden');
    } else if (window.isKioskMode) {
        // 🔓 Kiosk (read-only) mode: sky blue padlock
        btn.className = 'header-auth-btn auth-kiosk';
        btn.title = (typeof t === 'function' ? t('auth.kiosk_tooltip') : "Read-only browsing mode (click to authenticate)") || "Read-only browsing mode (click to authenticate)";
        if (iconLockClosed) iconLockClosed.classList.remove('hidden');
        if (iconLockOpen) iconLockOpen.classList.add('hidden');
    } else {
        // 🔒 Mode Locked / Unauthorized: closed padlock in rose
        btn.className = 'header-auth-btn auth-unauthorized';
        btn.title = typeof t === 'function' ? t('auth.title', 'Authentication required') : 'Authentication required';
        if (iconLockClosed) iconLockClosed.classList.remove('hidden');
        if (iconLockOpen) iconLockOpen.classList.add('hidden');
    }
}

function handleAuthButtonClick() {
    if (!window.isAuthRequired) {
        showOpenLanModal();
    } else if (window.isAuthenticated) {
        logoutApiToken();
    } else {
        showAuthModal(false);
    }
}

function showOpenLanModal() {
    const modal = document.getElementById('openLanModal');
    if (modal) modal.classList.remove('hidden');
}

function hideOpenLanModal() {
    const modal = document.getElementById('openLanModal');
    if (modal) modal.classList.add('hidden');
}

function setupOpenLanModalListeners() {
    const btnClose = document.getElementById('btnOpenLanClose');
    const modal = document.getElementById('openLanModal');

    if (btnClose) {
        btnClose.addEventListener('click', hideOpenLanModal);
    }
    if (modal) {
        modal.addEventListener('click', (e) => {
            if (e.target === modal) hideOpenLanModal();
        });
    }
    document.addEventListener('keydown', (e) => {
        if (e.key === 'Escape') hideOpenLanModal();
    });
}

function logoutApiToken() {
    setApiToken('');
    window.isAuthenticated = false;
    updateLogoutButton();
    const input = document.getElementById('authTokenInput');
    if (input) input.value = '';
    const cfgInput = document.getElementById('cfgClientToken');
    if (cfgInput) cfgInput.value = '';
    if (typeof updateClientTokenBadge === 'function') updateClientTokenBadge();

    if (!window.isKioskMode) {
        stopTelemetryPolling();
        if (typeof stopLogStream === 'function') {
            stopLogStream();
        }
        showAuthModal(false);
    } else {
        hideAuthModal();
    }
}

function setupAuthModalListeners() {
    const btnSubmit = document.getElementById('btnAuthSubmit');
    const input = document.getElementById('authTokenInput');
    const btnCancel = document.getElementById('btnAuthCancel');
    const modal = document.getElementById('authModal');

    if (btnSubmit) {
        btnSubmit.addEventListener('click', submitAuthToken);
    }
    if (input) {
        input.addEventListener('keydown', (e) => {
            if (e.key === 'Enter') {
                e.preventDefault();
                submitAuthToken();
            }
        });
    }
    if (btnCancel) {
        btnCancel.addEventListener('click', hideAuthModal);
    }
    if (modal) {
        modal.addEventListener('click', (e) => {
            if (e.target === modal && window.isKioskMode) {
                hideAuthModal();
            }
        });
    }
    document.addEventListener('keydown', (e) => {
        if (e.key === 'Escape' && window.isKioskMode) {
            hideAuthModal();
        }
    });
    setupOpenLanModalListeners();
}

async function submitAuthToken() {
    const input = document.getElementById('authTokenInput');
    const candidate = input ? input.value.trim() : '';
    if (!candidate) {
        showAuthModal(true);
        return;
    }
    try {
        const res = await fetch('/api/auth/status', {
            headers: { 'Authorization': `Bearer ${candidate}` }
        });
        const status = await res.json();
        if (status.authenticated) {
            setApiToken(candidate);
            window.isAuthResolved = true;
            window.isAuthRequired = !!status.auth_required;
            window.isAuthenticated = true;
            window.isKioskMode = !!status.kiosk_mode;
            updateLogoutButton();
            hideAuthModal();
            if (typeof updateClientTokenBadge === 'function') updateClientTokenBadge();
            if (typeof updateSystemModesUi === 'function') {
                updateSystemModesUi(window.isSnifferMode, window.isKioskMode);
            }
            const cfgInput = document.getElementById('cfgClientToken');
            if (cfgInput) cfgInput.value = candidate;
            await onAuthenticatedStart();
        } else {
            showAuthModal(true);
        }
    } catch (err) {
        console.error('Auth submission error', err);
        showAuthModal(true);
    }
}

async function checkAuthAndStart() {
    try {
        const token = getApiToken();
        const headers = token ? { 'Authorization': `Bearer ${token}` } : {};
        const res = await fetch('/api/auth/status', { headers });
        const status = await res.json();
        window.isAuthResolved = true;
        window.isAuthRequired = !!status.auth_required;
        window.isAuthenticated = !!status.authenticated;
        window.isKioskMode = !!status.kiosk_mode;
        updateLogoutButton();
        if (typeof updateSystemModesUi === 'function') {
            updateSystemModesUi(window.isSnifferMode, window.isKioskMode);
        }

        if (window.isAuthRequired && !window.isAuthenticated) {
            if (!window.isKioskMode) {
                showAuthModal(false);
            } else {
                hideAuthModal();
                await onAuthenticatedStart();
            }
        } else {
            hideAuthModal();
            await onAuthenticatedStart();
        }
    } catch (err) {
        console.error('Auth status check failed', err);
        showAuthModal(false);
    }
}

async function onAuthenticatedStart() {
    await Promise.all([
        fetchInfo(),
        fetchTelemetry()
    ]);
    startTelemetryPolling();
    if (!consoleInitialized) {
        consoleInitialized = true;
        initConsole();
    } else {
        const consolePanel = document.getElementById('consolePanel');
        if (consolePanel && !consolePanel.classList.contains('hidden') && typeof startLogStream === 'function') {
            startLogStream();
        }
    }
    if (!sessionsInitialized && typeof initSessions === 'function') {
        sessionsInitialized = true;
        initSessions();
    }
    if (!configInitialized && typeof initConfig === 'function') {
        configInitialized = true;
        initConfig();
    }
}

// Global wake-up trigger for mobile browsers returning from sleep/background
document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') {
        if (isOfflineReconnecting) {
            probeServerReconnection();
        } else if (window.canReadData()) {
            fetchTelemetry();
            fetchInfo();
        }
    }
});
window.addEventListener('focus', () => {
    if (isOfflineReconnecting) {
        probeServerReconnection();
    } else if (window.canReadData()) {
        fetchTelemetry();
    }
});

async function fetchInfo() {
    if (!window.canReadData()) return;
    try {
        const sideQuery = window.currentSide ? `?side=${window.currentSide}` : '';
        const response = await apiFetch(`/api/station${sideQuery}`);
        if (!response.ok) return;
        const station = await response.json();

        // Dual charge point banner visibility
        const pointBanner = document.getElementById('pointSelectorBanner');
        const wasDual = window.isDualStation;
        if (station.is_dual) {
            window.isDualStation = true;
            if (pointBanner) pointBanner.classList.remove('hidden');
        } else {
            window.isDualStation = false;
            if (pointBanner) pointBanner.classList.add('hidden');
        }
        if (wasDual !== window.isDualStation && typeof renderLogs === 'function') {
            renderLogs();
        }

        if (station.bluetooth_enabled !== null && station.bluetooth_enabled !== undefined) {
            btToggle.checked = station.bluetooth_enabled;
            updateBleStatusIndicator(station.bluetooth_enabled);
        }

        const modelRef = station.model || station.reference;
        const hwVer = station.hardware_version;
        const swVer = station.firmware_version || station.software_version;
        let line1 = [];
        if (modelRef) line1.push(`Ref: ${modelRef}`);
        if (hwVer) line1.push(`HW: ${hwVer}`);
        if (swVer) line1.push(`SW: ${swVer}`);
        boardInfo.innerText = line1.length > 0 ? line1.join(' | ') : t('info.not_available');

        const prodDate = station.production_date || station.week_year_production;
        let line2 = [];
        if (station.serial_number) line2.push(`SN: ${station.serial_number}`);
        if (prodDate) line2.push(`Prod: ${prodDate}`);
        if (station.board_code) line2.push(`Code: ${station.board_code}`);
        subInfo.innerText = line2.length > 0 ? line2.join(' | ') : '';

        if (station.link_version) {
            window.linkVersion = station.link_version;
            const lbl = document.getElementById('lblLinkVersion');
            if (lbl) lbl.innerText = `v${station.link_version}`;
            const cfgVer = document.getElementById('cfgAppVersion');
            if (cfgVer) cfgVer.innerText = `v${station.link_version}`;
        }

        if (station.update) {
            updateVersionStatusUi(station.update);
        }

        window.customFirmwareActive = station.custom_firmware_active === true;
        const hdrCustomFw = document.getElementById('hdrCustomFwBadge');
        const sysCustomFwRow = document.getElementById('sysCustomFwRow');
        const sysCustomFwAbout = document.getElementById('sysCustomFwAbout');
        const aboutText = station.custom_firmware_about || '';
        if (hdrCustomFw) {
            hdrCustomFw.classList.toggle('hidden', !window.customFirmwareActive);
            if (aboutText) {
                hdrCustomFw.title = aboutText;
            }
        }
        if (sysCustomFwRow) {
            sysCustomFwRow.classList.toggle('hidden', !window.customFirmwareActive);
        }
        if (sysCustomFwAbout) {
            sysCustomFwAbout.classList.toggle('hidden', !window.customFirmwareActive || !aboutText);
            sysCustomFwAbout.innerText = aboutText;
        }

        if (station.capabilities && station.capabilities.is_known && station.capabilities.has_tic) {
            window.stationCapabilities = station.capabilities;
            window.stationHasTic = true;
        } else {
            window.stationCapabilities = station.capabilities || null;
            // Unknown or missing hardware specs defaults strictly to false (minimum features)
            window.stationHasTic = false;
        }
        if (typeof applyTicCapabilities === 'function') {
            applyTicCapabilities(window.stationHasTic);
        }
        if (typeof updateSliderBounds === 'function') {
            const caps = window.stationCapabilities;
            const minAmps = (caps && caps.min_current_amps != null)
                ? caps.min_current_amps
                : (window.customFirmwareActive ? 6 : 7);
            const maxAmps = (caps && caps.max_current_amps != null)
                ? caps.max_current_amps
                : 32;
            updateSliderBounds(minAmps, maxAmps, window.customFirmwareActive);
        }

        if (station.serial_connection && station.serial_connection.sniffer_mode !== undefined) {
            window.isSnifferMode = !!station.serial_connection.sniffer_mode;
            if (typeof updateSystemModesUi === 'function') {
                updateSystemModesUi(window.isSnifferMode, window.isKioskMode);
            }
        }

        window.boardInfoComplete = !!(modelRef && swVer && station.serial_number);

    } catch (err) {
        console.error("Info error", err);
    }
}


function updateUsbStatus(serial) {
    if (!serial) return;
    const status = serial.status;
    window.isUsbConnected = (status === 'usb_connected');

    const usbLed = document.getElementById('usbLed');
    const usbAlertBanner = document.getElementById('usbAlertBanner');
    const usbAlertIcon = document.getElementById('usbAlertIcon');
    const usbAlertText = document.getElementById('usbAlertText');
    const controlsPanel = document.getElementById('controlsPanel');

    // Alert badge on System tab
    const tabSystemBadge = document.getElementById('tabSystemBadge');
    const tabSystemBadgePing = document.getElementById('tabSystemBadgePing');
    const tabSystemBadgeDot = document.getElementById('tabSystemBadgeDot');

    // USB details and ports in System panel
    const sysUsbDetails = document.getElementById('sysUsbDetails');
    const cfgSerialPort = document.getElementById('cfgSerialPort');
    const cfgBaudRate = document.getElementById('cfgBaudRate');

    if (cfgSerialPort && serial.port) {
        cfgSerialPort.innerText = serial.port;
    }
    if (cfgBaudRate && serial.baud_rate) {
        cfgBaudRate.innerText = `${serial.baud_rate} baud`;
    }

    if (!usbLed || !usbAlertBanner) return;

    if (status === 'usb_connected') {
        usbLed.className = 'sys-led sys-led-emerald';
        usbAlertBanner.className = 'sys-alert-banner hidden';
        if (controlsPanel && !isActionPending && !window.isSnifferMode) {
            controlsPanel.classList.remove('opacity-40', 'pointer-events-none');
            controlsPanel.removeAttribute('title');
        }

        if (tabSystemBadge) tabSystemBadge.classList.add('hidden');

        if (sysUsbDetails) {
            const rxInfo = serial.last_rx_secs_ago != null ? ` • ${serial.last_rx_secs_ago}s` : '';
            sysUsbDetails.innerText = `✓ ${t('usb.status_connected')}${rxInfo}`;
            sysUsbDetails.className = 'sys-usb-details sys-usb-ok';
        }
    } else if (status === 'usb_connecting') {
        usbLed.className = 'sys-led sys-led-amber animate-pulse';
        usbAlertBanner.className = 'sys-alert-banner sys-alert-warn';
        if (usbAlertIcon) usbAlertIcon.innerText = '⏳';
        if (usbAlertText) usbAlertText.innerText = t('usb.alert_connecting');
        if (controlsPanel && !isActionPending) {
            controlsPanel.classList.add('opacity-40', 'pointer-events-none');
            controlsPanel.title = t('usb.controls_disabled');
        }

        if (tabSystemBadge) tabSystemBadge.classList.remove('hidden');
        if (tabSystemBadgePing) tabSystemBadgePing.className = 'animate-ping absolute inline-flex h-full w-full rounded-full bg-amber-400 opacity-75';
        if (tabSystemBadgeDot) tabSystemBadgeDot.className = 'relative inline-flex rounded-full h-2.5 w-2.5 bg-amber-500 border border-slate-900';

        if (sysUsbDetails) {
            sysUsbDetails.innerText = t('usb.alert_connecting');
            sysUsbDetails.className = 'sys-usb-details sys-usb-warn';
        }
    } else if (status === 'usb_no_response') {
        usbLed.className = 'sys-led sys-led-amber animate-pulse';
        usbAlertBanner.className = 'sys-alert-banner sys-alert-warn';
        if (usbAlertIcon) usbAlertIcon.innerText = '⚠️';
        if (usbAlertText) usbAlertText.innerText = t('usb.alert_no_response');
        if (controlsPanel && !isActionPending) {
            controlsPanel.classList.add('opacity-40', 'pointer-events-none');
            controlsPanel.title = t('usb.controls_disabled');
        }

        if (tabSystemBadge) tabSystemBadge.classList.remove('hidden');
        if (tabSystemBadgePing) tabSystemBadgePing.className = 'animate-ping absolute inline-flex h-full w-full rounded-full bg-amber-400 opacity-75';
        if (tabSystemBadgeDot) tabSystemBadgeDot.className = 'relative inline-flex rounded-full h-2.5 w-2.5 bg-amber-500 border border-slate-900';

        if (sysUsbDetails) {
            sysUsbDetails.innerText = t('usb.alert_no_response');
            sysUsbDetails.className = 'sys-usb-details sys-usb-warn';
        }
    } else {
        // usb_disconnected
        usbLed.className = 'sys-led sys-led-rose animate-pulse';
        usbAlertBanner.className = 'sys-alert-banner';
        if (usbAlertIcon) usbAlertIcon.innerText = '🔴';
        if (usbAlertText) usbAlertText.innerText = t('usb.alert_disconnected');
        if (controlsPanel && !isActionPending) {
            controlsPanel.classList.add('opacity-40', 'pointer-events-none');
            controlsPanel.title = t('usb.controls_disabled');
        }

        if (tabSystemBadge) tabSystemBadge.classList.remove('hidden');
        if (tabSystemBadgePing) tabSystemBadgePing.className = 'animate-ping absolute inline-flex h-full w-full rounded-full bg-rose-400 opacity-75';
        if (tabSystemBadgeDot) tabSystemBadgeDot.className = 'relative inline-flex rounded-full h-2.5 w-2.5 bg-rose-500 border border-slate-900';

        if (sysUsbDetails) {
            sysUsbDetails.innerText = t('usb.alert_disconnected');
            sysUsbDetails.className = 'sys-usb-details sys-usb-err';
        }
    }
}

async function fetchTelemetry() {
    if (!window.canReadData()) return;
    const reqSeq = ++telemetryRequestSeq;
    try {
        const response = await apiFetch('/api/state');
        if (!response.ok) return;
        const snapshot = await response.json();
        lastSuccessfulTelemetrySeq = Math.max(lastSuccessfulTelemetrySeq, reqSeq);
        if (isOfflineReconnecting) {
            clearOfflineReconnection();
            window.lastVisualState = undefined;
            if (!telemetryTimer) {
                startTelemetryPolling();
            }
            const consolePanel = document.getElementById('consolePanel');
            if (consolePanel && !consolePanel.classList.contains('hidden') && typeof startLogStream === 'function') {
                startLogStream();
            }
        }
        const station = snapshot.station;
        const connectors = snapshot.connectors || [];

        window.lastState = snapshot;
        window.lastStation = station;

        if (station && station.serial_connection) {
            updateUsbStatus(station.serial_connection);
        }

        if (station && station.update) {
            updateVersionStatusUi(station.update);
        }

        // Auto-refresh board info if incomplete once USB communication is confirmed
        if (!window.boardInfoComplete && window.isUsbConnected) {
            fetchInfo();
        }

        const targetSide = window.currentSide || 1;
        const conn = connectors.find(c => c.id === targetSide) || connectors[0];
        if (!conn) return;

        window.lastConnector = conn;

        const appliedAmps = conn.control.applied_limit_amps ?? conn.control.setpoint_amps;
        const setpointAmps = conn.control.setpoint_amps;
        window.lastAppliedLimitAmps = appliedAmps;
        window.lastSetpointAmps = setpointAmps;

        // Adapter object so existing UI helpers & session logic retain seamless access
        const data = {
            serial: station ? station.serial_connection : null,
            voltage: conn.meter.voltage_v,
            voltage_source: conn.meter.voltage_source,
            voltage_ttl_remaining_s: conn.meter.voltage_ttl_remaining_s,
            current: conn.meter.current_a,
            power: conn.meter.power_w,
            energy: conn.meter.energy_total_wh,
            error_code: conn.status.error_code,
            eliot_limit_amps: conn.control.setpoint_amps,
            applied_limit_amps: appliedAmps,
            greenup_state: conn.status.raw_code,
            iec_state: conn.status.iec,
            charge_authorized: conn.control.charge_authorized,
            session_stopped: conn.status.session_stopped,
            active_socket: conn.status.active_socket,
            charge_complete: conn.status.charge_complete,
            tic_mode: conn.grid.tic_mode,
            sniffer_mode: (station && station.serial_connection) ? !!station.serial_connection.sniffer_mode : false,
        };
        window.lastTelemetry = data;
        window.lastStation = station;

        if (!window.isUsbConnected) {
            renderVoltageCard(station, conn);
            renderCurrentCard(station, conn);
            valPower.innerText = '--';
            renderEnergyCard(conn);
            if (typeof updateAppliedLimitBadge === 'function') {
                updateAppliedLimitBadge(null, null);
            }
        } else {
            renderVoltageCard(station, conn);
            renderCurrentCard(station, conn);
            valPower.innerText = (conn.meter.power_w).toFixed(0);
            renderEnergyCard(conn);
        }

        if (conn.status.error_code && conn.status.error_code !== "0000" && conn.status.error_code !== "") {
            const desc = t('hardware_errors.' + conn.status.error_code, conn.status.error_description);
            const descText = (desc && desc !== 'hardware_errors.' + conn.status.error_code) ? ` - ${desc}` : '';
            lblError.innerText = `${t('error.hardware_code')}${conn.status.error_code}${descText}`;
        } else {
            lblError.innerText = "";
        }

        const caps = (station && station.capabilities) || window.stationCapabilities;
        const minAllowed = conn.control.min_allowed_amps ?? (caps && caps.min_current_amps) ?? 7;
        const maxHardware = conn.control.max_hardware_amps ?? (caps && caps.max_current_amps) ?? 32;
        const isCustomFloat = window.customFirmwareActive || conn.control.setpoint_amps_f != null;
        if (typeof updateSliderBounds === 'function') {
            updateSliderBounds(minAllowed, maxHardware, isCustomFloat);
        }

        const displaySetpoint = (isCustomFloat && conn.control.setpoint_amps_f != null)
            ? conn.control.setpoint_amps_f
            : conn.control.setpoint_amps;

        if (displaySetpoint != null && !isDraggingSlider && !isActionPending) {
            slider.value = displaySetpoint;
            lblSlider.innerText = displaySetpoint + " A";
        }
        if (typeof updateAppliedLimitBadge === 'function') {
            const currentTarget = isDraggingSlider ? Number(slider.value) : displaySetpoint;
            updateAppliedLimitBadge(appliedAmps, currentTarget);
        }

        lastReportedState = conn.status.raw_code;
        updateLinky(conn.grid.tic_mode);
        updateVisuals(conn.status.raw_code, conn.status.charge_complete, conn.status.iec, conn.status.error_code, conn.status.session_stopped, conn.control.charge_authorized, conn.status.active_socket);

        const isSniffer = (station && station.serial_connection) ? !!station.serial_connection.sniffer_mode : false;
        window.isSnifferMode = isSniffer;
        if (typeof updateSystemModesUi === 'function') {
            updateSystemModesUi(isSniffer, window.isKioskMode);
        }

        if (typeof onTelemetryUpdateForSessions === 'function') {
            onTelemetryUpdateForSessions(data);
        }
        updateSessionLifetimeBadge(conn, Boolean(station && station.is_dual));

    } catch (err) {
        if (reqSeq !== telemetryRequestSeq || lastSuccessfulTelemetrySeq > reqSeq) {
            return;
        }
        console.error("Polling error", err);
        handleServerOffline();
    }
}

function updateBleStatusIndicator(enabled) {
    const bar = document.getElementById('bleStatusBar');
    const dot = document.getElementById('bleStatusDot');
    const txt = document.getElementById('bleStatusText');
    if (!bar || !dot || !txt) return;
    if (enabled) {
        bar.className = 'sys-status-bar sys-status-bar-on';
        dot.className = 'sys-led sys-led-sky';
        txt.setAttribute('data-i18n', 'system.ble_status_on');
        txt.innerText = (typeof t === 'function' ? t('system.ble_status_on') : 'Bluetooth enabled on the station') || 'Bluetooth enabled on the station';
    } else {
        bar.className = 'sys-status-bar sys-status-bar-off';
        dot.className = 'sys-led sys-led-muted';
        txt.setAttribute('data-i18n', 'system.ble_status_off');
        txt.innerText = (typeof t === 'function' ? t('system.ble_status_off') : 'Bluetooth disabled on the station') || 'Bluetooth disabled on the station';
    }
}

async function toggleBluetooth() {
    const btToggle = document.getElementById('btToggle');
    if (!btToggle) return;
    if (window.isAuthRequired && !window.isAuthenticated) {
        btToggle.checked = !btToggle.checked;
        showAuthModal(false);
        return;
    }
    const desiredState = btToggle.checked;
    btToggle.disabled = true;

    // Show temporary transition status directly inside bleStatusBar (keeps height fixed and compact)
    const bleTxt = document.getElementById('bleStatusText');
    const bleDot = document.getElementById('bleStatusDot');
    if (bleTxt) bleTxt.innerText = typeof t === 'function' ? t('system.ble_pending', 'Switching...') : 'Switching...';
    if (bleDot) bleDot.className = 'sys-led sys-led-sky animate-ping';

    try {
        const sideQuery = window.currentSide ? `?side=${window.currentSide}` : '';
        const response = await apiFetch(`/api/bluetooth${sideQuery}`, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ enabled: desiredState })
        });

        if (!response.ok) {
            const data = await response.json();
            alert(t('alert.error') + (data.error || 'Error'));
            btToggle.checked = !desiredState;
            updateBleStatusIndicator(!desiredState);
        } else {
            updateBleStatusIndicator(desiredState);
        }
        setTimeout(fetchInfo, 1000);
    } catch (error) {
        console.error(error);
        btToggle.checked = !desiredState;
        updateBleStatusIndicator(!desiredState);
    } finally {
        btToggle.disabled = false;
    }
}

async function sendPostAction(url, bodyObj = null) {
    if (window.isAuthRequired && !window.isAuthenticated) {
        showAuthModal(false);
        return;
    }
    if (window.isSnifferMode) {
        alert(typeof t === 'function' ? t('controls.local_mode_notice', 'Passive mode active: commands are locked.') : 'Passive mode active: commands are locked.');
        return;
    }
    if (!window.isUsbConnected) {
        alert(t('usb.controls_disabled'));
        return;
    }
    lockControls();
    try {
        let reqUrl = url;
        if (window.currentSide && !reqUrl.includes('side=')) {
            const sep = reqUrl.includes('?') ? '&' : '?';
            reqUrl = `${reqUrl}${sep}side=${window.currentSide}`;
        }
        let opts = { method: 'POST' };
        if (bodyObj) { opts.headers = {'Content-Type': 'application/json'}; opts.body = JSON.stringify(bodyObj); }
        await apiFetch(reqUrl, opts);
    } catch (err) {
        console.error(err);
    }
    setTimeout(() => {
        unlockControls();
        fetchTelemetry();
    }, 1000);
}

// ---------------------------------------------------------------------------
// Software Update Status & Modal
// ---------------------------------------------------------------------------

function getUpdateLedClass(status) {
    switch (status) {
        case 'up_to_date':
            return 'sys-led sys-led-sky';
        case 'minor_available':
            return 'sys-led sys-led-amber';
        case 'major_available':
            return 'sys-led sys-led-rose';
        default:
            return 'sys-led sys-led-muted';
    }
}

function getUpdateBadgeClass(status) {
    switch (status) {
        case 'up_to_date':
            return 'sys-badge sys-badge-sky';
        case 'minor_available':
            return 'sys-badge sys-badge-amber';
        case 'major_available':
            return 'sys-badge sys-badge-rose';
        default:
            return 'sys-badge sys-badge-muted';
    }
}

function getUpdateStatusLabel(status) {
    if (typeof t === 'function') {
        const key = `update.status_${status || 'unknown'}`;
        const translated = t(key);
        if (translated && translated !== key) return translated;
    }
    switch (status) {
        case 'up_to_date': return 'Up to date';
        case 'minor_available': return 'Update available';
        case 'major_available': return 'Major update';
        default: return 'GitHub unreachable';
    }
}

function getUpdateStatusDesc(status) {
    if (typeof t === 'function') {
        const key = `update.desc_${status || 'unknown'}`;
        const translated = t(key);
        if (translated && translated !== key) return translated;
    }
    return '';
}

function updateVersionStatusUi(updateInfo) {
    if (!updateInfo) return;
    window.lastUpdateInfo = updateInfo;

    const status = updateInfo.status || 'unknown';
    const ledClass = `${getUpdateLedClass(status)} update-dot`;
    const tooltip = getUpdateStatusLabel(status) + (updateInfo.latest_version ? ` (v${updateInfo.latest_version})` : '');

    const hdrDot = document.getElementById('hdrVersionDot');
    if (hdrDot) hdrDot.className = ledClass;

    const sysDot = document.getElementById('sysVersionDot');
    if (sysDot) sysDot.className = ledClass;

    const btnHdr = document.getElementById('btnHdrUpdate');
    if (btnHdr) btnHdr.title = tooltip;

    const btnSys = document.getElementById('btnSysUpdate');
    if (btnSys) btnSys.title = tooltip;

    const modal = document.getElementById('updateModal');
    if (modal && !modal.classList.contains('hidden')) {
        renderUpdateModalContent(updateInfo);
    }
}

function renderUpdateModalContent(info) {
    const data = info || window.lastUpdateInfo || {
        status: 'unknown',
        current_version: window.linkVersion || '--',
        release_url: 'https://github.com/BolzaW/greenup-link/releases'
    };
    const status = data.status || 'unknown';

    const dot = document.getElementById('updModalDot');
    if (dot) dot.className = getUpdateLedClass(status);

    const badge = document.getElementById('updModalStatusBadge');
    if (badge) {
        badge.className = getUpdateBadgeClass(status);
        badge.innerText = getUpdateStatusLabel(status);
    }

    const desc = document.getElementById('updModalDesc');
    if (desc) desc.innerText = getUpdateStatusDesc(status);

    const curEl = document.getElementById('updModalCurrent');
    if (curEl) {
        const cv = data.current_version || window.linkVersion || '--';
        curEl.innerText = cv.startsWith('v') ? cv : `v${cv}`;
    }

    const latEl = document.getElementById('updModalLatest');
    if (latEl) {
        latEl.innerText = data.latest_version ? `v${data.latest_version}` : '--';
        latEl.className = status === 'major_available'
            ? 'text-sm font-mono font-bold text-rose-400'
            : status === 'minor_available'
                ? 'text-sm font-mono font-bold text-amber-400'
                : status === 'up_to_date'
                    ? 'text-sm font-mono font-bold text-sky-400'
                    : 'text-sm font-mono font-bold text-slate-400';
    }

    const metaEl = document.getElementById('updModalMeta');
    if (metaEl) {
        metaEl.textContent = '';
        const appendMetaRow = (label, value) => {
            const row = document.createElement('div');
            row.appendChild(document.createTextNode(`${label} : `));
            const valSpan = document.createElement('span');
            valSpan.className = 'text-slate-200 font-mono';
            valSpan.textContent = value;
            row.appendChild(valSpan);
            metaEl.appendChild(row);
        };
        if (data.published_at) {
            const pubLabel = typeof t === 'function' ? t('update.published_label', 'Published on') : 'Published on';
            const d = new Date(data.published_at);
            appendMetaRow(pubLabel, isNaN(d) ? String(data.published_at) : d.toLocaleDateString());
        }
        if (data.last_checked) {
            const chkLabel = typeof t === 'function' ? t('update.checked_label', 'Last checked') : 'Last checked';
            const d = new Date(data.last_checked);
            appendMetaRow(chkLabel, isNaN(d) ? String(data.last_checked) : d.toLocaleString());
        }
    }

    const notesWrap = document.getElementById('updModalNotesWrap');
    const notesEl = document.getElementById('updModalNotes');
    if (notesWrap && notesEl) {
        if (data.release_notes) {
            notesEl.textContent = data.release_notes;
            notesWrap.classList.remove('hidden');
        } else {
            notesWrap.classList.add('hidden');
        }
    }

    const linkEl = document.getElementById('updModalDownloadLink');
    if (linkEl) {
        linkEl.href = data.release_url || 'https://github.com/BolzaW/greenup-link/releases';
    }
}

function openUpdateModal() {
    const modal = document.getElementById('updateModal');
    if (!modal) return;
    const fb = document.getElementById('updModalFeedback');
    if (fb) fb.classList.add('hidden');
    renderUpdateModalContent(window.lastUpdateInfo);
    modal.classList.remove('hidden');
}

function closeUpdateModal() {
    const modal = document.getElementById('updateModal');
    if (modal) modal.classList.add('hidden');
}

async function triggerManualUpdateCheck() {
    if (window.isAuthRequired && !window.isAuthenticated) {
        closeUpdateModal();
        if (typeof showAuthModal === 'function') showAuthModal(false);
        return;
    }
    const btn = document.getElementById('btnUpdateCheckNow');
    const fb = document.getElementById('updModalFeedback');
    if (btn) {
        btn.disabled = true;
        btn.innerText = typeof t === 'function' ? t('update.btn_checking') : 'Checking...';
    }
    if (fb) fb.classList.add('hidden');

    try {
        const res = await apiFetch('/api/update/check', { method: 'POST' });
        const payload = await res.json();
        if (payload && payload.update) {
            updateVersionStatusUi(payload.update);
            renderUpdateModalContent(payload.update);
        }
        if (res.status === 429 && fb) {
            const secs = payload.retry_after_secs || 30;
            const tpl = typeof t === 'function' ? t('update.cooldown_msg') : 'Please wait {secs}s before checking again.';
            fb.innerText = tpl.replace('{secs}', secs);
            fb.classList.remove('hidden');
        }
    } catch (e) {
        console.error('Update check error:', e);
    } finally {
        if (btn) {
            btn.disabled = false;
            btn.innerText = typeof t === 'function' ? t('update.btn_check') : 'Check now';
        }
    }
}

window.energyDisplayMode = localStorage.getItem('greenup_energy_display_mode') === 'lifetime' ? 'lifetime' : 'session';
window.phaseDisplayMode = localStorage.getItem('greenup_phase_display_mode') === '1p' ? '1p' : '3p';

function isThreePhaseStation(station, conn) {
    const caps = (station && station.capabilities) || window.stationCapabilities;
    if (caps && caps.phases === 3) return true;
    if (conn && conn.meter && Array.isArray(conn.meter.currents_a)) {
        if (conn.meter.currents_a[1] > 0.05 || conn.meter.currents_a[2] > 0.05) {
            return true;
        }
    }
    return false;
}

function updatePhaseToggleUi(isTriStation) {
    const is3p = window.phaseDisplayMode === '3p';
    document.querySelectorAll('.js-phase-mode-toggle').forEach((btn) => {
        btn.classList.toggle('hidden', !isTriStation);
    });
    document.querySelectorAll('.js-phase-1p-label').forEach((el) => {
        el.classList.toggle('active', !is3p);
    });
    document.querySelectorAll('.js-phase-3p-label').forEach((el) => {
        el.classList.toggle('active', is3p);
    });
}

function setPhaseDisplayMode(mode) {
    window.phaseDisplayMode = mode === '1p' ? '1p' : '3p';
    localStorage.setItem('greenup_phase_display_mode', window.phaseDisplayMode);
    const station = window.lastStation || null;
    const conn = window.lastConnector || null;
    renderVoltageCard(station, conn);
    renderCurrentCard(station, conn);
}

function voltageSourceTooltip(source, remainingSecs) {
    const suffix = remainingSecs != null ? ` (${remainingSecs}s)` : '';
    if (source === 'external') {
        return (typeof t === 'function' ? t('telemetry.voltage_external_tooltip') : 'Grid voltage measured by external source') + suffix;
    }
    if (source === 'tic') {
        return (typeof t === 'function' ? t('telemetry.voltage_tic_tooltip') : 'Grid voltage measured by Linky TIC (URMS)') + suffix;
    }
    return typeof t === 'function' ? t('telemetry.voltage_default_tooltip') : 'Default theoretical grid voltage (230 V)';
}

function renderVoltageCard(station, conn) {
    const isTriStation = isThreePhaseStation(station, conn);
    updatePhaseToggleUi(isTriStation);
    const showTri = isTriStation && window.phaseDisplayMode === '3p';
    if (cardVoltage) cardVoltage.classList.toggle('telemetry-card-tri', showTri);
    if (voltageMonoWrap) voltageMonoWrap.classList.toggle('hidden', showTri);
    if (voltageTriWrap) voltageTriWrap.classList.toggle('hidden', !showTri);

    const connected = window.isUsbConnected && conn && conn.meter;
    if (showTri) {
        const voltages = connected && Array.isArray(conn.meter.voltages_v)
            ? conn.meter.voltages_v
            : [null, null, null];
        const sources = connected && Array.isArray(conn.meter.voltage_sources)
            ? conn.meter.voltage_sources
            : ['default', 'default', 'default'];
        const remaining = connected ? conn.meter.voltage_ttl_remaining_s : null;

        for (let i = 0; i < 3; i++) {
            const valEl = document.getElementById(`valVoltageL${i + 1}`);
            const unitEl = document.getElementById(`valVoltageUnitL${i + 1}`);
            if (!valEl) continue;
            if (!connected || voltages[i] == null || !isFinite(voltages[i])) {
                valEl.textContent = '--';
                valEl.className = 'telemetry-tri-val is-idle';
                valEl.title = '';
                if (unitEl) unitEl.className = 'telemetry-tri-unit is-idle';
            } else {
                const src = sources[i] || 'default';
                const stateCls = src === 'external' ? 'is-external' : (src === 'tic' ? 'is-tic' : 'is-default');
                valEl.textContent = voltages[i].toFixed(1);
                valEl.className = `telemetry-tri-val ${stateCls}`;
                valEl.title = `L${i + 1} — ${voltageSourceTooltip(src, src === 'default' ? null : remaining)}`;
                if (unitEl) unitEl.className = `telemetry-tri-unit ${stateCls}`;
            }
        }
        return;
    }

    if (!valVoltage) return;
    if (!connected) {
        valVoltage.textContent = '--';
        valVoltage.className = 'text-3xl font-extrabold text-white font-mono tracking-tight transition-colors duration-200';
        if (valVoltageUnit) valVoltageUnit.className = 'text-slate-500 font-semibold transition-colors duration-200';
        valVoltage.title = '';
    } else {
        const useL1 = isTriStation && Array.isArray(conn.meter.voltages_v) && conn.meter.voltages_v[0] != null && isFinite(conn.meter.voltages_v[0]);
        const v = useL1 ? conn.meter.voltages_v[0] : conn.meter.voltage_v;
        const src = (isTriStation && Array.isArray(conn.meter.voltage_sources) && conn.meter.voltage_sources[0])
            ? conn.meter.voltage_sources[0]
            : (conn.meter.voltage_source || 'default');
        valVoltage.textContent = v.toFixed(1);
        if (src === 'external') {
            valVoltage.className = 'text-3xl font-extrabold text-sky-400 font-mono tracking-tight transition-colors duration-200';
            if (valVoltageUnit) valVoltageUnit.className = 'text-sky-600 font-semibold transition-colors duration-200';
        } else if (src === 'tic') {
            valVoltage.className = 'text-3xl font-extrabold text-emerald-400 font-mono tracking-tight transition-colors duration-200';
            if (valVoltageUnit) valVoltageUnit.className = 'text-emerald-600 font-semibold transition-colors duration-200';
        } else {
            valVoltage.className = 'text-3xl font-extrabold text-white font-mono tracking-tight transition-colors duration-200';
            if (valVoltageUnit) valVoltageUnit.className = 'text-slate-500 font-semibold transition-colors duration-200';
        }
        const tip = voltageSourceTooltip(src, src === 'default' ? null : conn.meter.voltage_ttl_remaining_s);
        valVoltage.title = isTriStation ? `L1 — ${tip}` : tip;
    }
}

function renderCurrentCard(station, conn) {
    const isTriStation = isThreePhaseStation(station, conn);
    const showTri = isTriStation && window.phaseDisplayMode === '3p';
    if (cardCurrent) cardCurrent.classList.toggle('telemetry-card-tri', showTri);
    if (currentMonoWrap) currentMonoWrap.classList.toggle('hidden', showTri);
    if (currentTriWrap) currentTriWrap.classList.toggle('hidden', !showTri);

    const connected = window.isUsbConnected && conn && conn.meter;
    const baseTooltip = typeof t === 'function' ? t('telemetry.current_tooltip') : 'Current measured by the charging station (serial port)';

    if (showTri) {
        const currents = connected && Array.isArray(conn.meter.currents_a)
            ? conn.meter.currents_a
            : [null, null, null];

        for (let i = 0; i < 3; i++) {
            const valEl = document.getElementById(`valCurrentL${i + 1}`);
            const unitEl = document.getElementById(`valCurrentUnitL${i + 1}`);
            if (!valEl) continue;
            if (!connected || currents[i] == null || !isFinite(currents[i])) {
                valEl.textContent = '--';
                valEl.className = 'telemetry-tri-val is-idle';
                valEl.title = '';
                if (unitEl) unitEl.className = 'telemetry-tri-unit is-idle';
            } else {
                const isActive = currents[i] > 0.1;
                const stateCls = isActive ? 'is-active' : 'is-idle';
                valEl.textContent = currents[i].toFixed(1);
                valEl.className = `telemetry-tri-val ${stateCls}`;
                valEl.title = `L${i + 1} — ${baseTooltip}`;
                if (unitEl) unitEl.className = `telemetry-tri-unit ${stateCls}`;
            }
        }
        return;
    }

    if (!valCurrent) return;
    if (!connected) {
        valCurrent.textContent = '--';
    } else {
        const useL1 = isTriStation && Array.isArray(conn.meter.currents_a) && conn.meter.currents_a[0] != null && isFinite(conn.meter.currents_a[0]);
        valCurrent.textContent = (useL1 ? conn.meter.currents_a[0] : conn.meter.current_a).toFixed(1);
    }
    valCurrent.title = isTriStation ? `L1 — ${baseTooltip}` : baseTooltip;
}

function formatLifetimeEnergyKwh(kwh) {
    if (kwh == null || !isFinite(kwh)) return '--';
    if (kwh < 100) return kwh.toFixed(2);
    if (kwh < 10000) return kwh.toFixed(1);
    return Math.round(kwh).toString();
}

function updateEnergyToggleUi() {
    const lblSession = document.getElementById('toggleEnergySessionLabel');
    const lblLifetime = document.getElementById('toggleEnergyLifetimeLabel');
    const isLifetime = window.energyDisplayMode === 'lifetime';
    if (lblSession) lblSession.classList.toggle('active', !isLifetime);
    if (lblLifetime) lblLifetime.classList.toggle('active', isLifetime);
}

function renderEnergyCard(conn) {
    updateEnergyToggleUi();
    if (!valEnergy) return;
    const isLifetime = window.energyDisplayMode === 'lifetime';
    const unitEl = valEnergyUnit || document.getElementById('valEnergyUnit');

    if (isLifetime) {
        if (unitEl) unitEl.textContent = 'kWh';
        const kwh = conn && conn.meter ? conn.meter.lifetime_energy_kwh : null;
        valEnergy.textContent = formatLifetimeEnergyKwh(kwh);
        valEnergy.setAttribute('data-i18n-title', 'telemetry.energy_lifetime_tooltip');
        valEnergy.title = typeof t === 'function' ? t('telemetry.energy_lifetime_tooltip') : 'Cumulative lifetime energy across sessions';
    } else {
        if (unitEl) unitEl.textContent = 'Wh';
        if (!window.isUsbConnected || !conn || !conn.meter || conn.meter.energy_total_wh == null) {
            valEnergy.textContent = '--';
        } else {
            valEnergy.textContent = conn.meter.energy_total_wh.toFixed(0);
        }
        valEnergy.setAttribute('data-i18n-title', 'telemetry.energy_tooltip');
        valEnergy.title = typeof t === 'function' ? t('telemetry.energy_tooltip') : 'Integrated calculated energy';
    }
}

function updateSessionLifetimeBadge(conn, isDual) {
    const badge = document.getElementById('sessionLifetimeBadge');
    if (!badge) return;
    const count = conn && conn.meter ? conn.meter.lifetime_sessions : null;
    if (count == null || !isFinite(count)) {
        badge.classList.add('hidden');
        badge.textContent = '';
        return;
    }
    const rounded = Math.round(count);
    const pointId = conn && conn.id != null ? conn.id : 1;
    badge.textContent = isDual ? `P${pointId} #${rounded}` : `#${rounded}`;
    const baseTitle = typeof t === 'function'
        ? t('sessions.lifetime_count_title', 'Total lifetime charging sessions (station EEPROM)')
        : 'Total lifetime charging sessions (station EEPROM)';
    badge.title = isDual ? `Point ${pointId} — ${baseTitle}` : baseTitle;
    badge.classList.remove('hidden');
}

function setEnergyDisplayMode(mode) {
    window.energyDisplayMode = mode === 'lifetime' ? 'lifetime' : 'session';
    localStorage.setItem('greenup_energy_display_mode', window.energyDisplayMode);
    renderEnergyCard(window.lastConnector || null);
}

document.addEventListener('DOMContentLoaded', () => {
    updateEnergyToggleUi();
    updatePhaseToggleUi(false);
    const btnEnergyToggle = document.getElementById('btnEnergyModeToggle');
    if (btnEnergyToggle) {
        btnEnergyToggle.addEventListener('click', () => {
            setEnergyDisplayMode(window.energyDisplayMode === 'lifetime' ? 'session' : 'lifetime');
        });
    }
    document.querySelectorAll('.js-phase-mode-toggle').forEach((btnPhaseToggle) => {
        btnPhaseToggle.addEventListener('click', () => {
            setPhaseDisplayMode(window.phaseDisplayMode === '3p' ? '1p' : '3p');
        });
    });

    const btnHdr = document.getElementById('btnHdrUpdate');
    const btnSys = document.getElementById('btnSysUpdate');
    const btnClose = document.getElementById('btnUpdateModalClose');
    const btnCheck = document.getElementById('btnUpdateCheckNow');
    const btnCopy = document.getElementById('btnCopyUpdateSsh');
    const modal = document.getElementById('updateModal');

    if (btnHdr) btnHdr.addEventListener('click', openUpdateModal);
    if (btnSys) btnSys.addEventListener('click', openUpdateModal);
    if (btnClose) btnClose.addEventListener('click', closeUpdateModal);
    if (btnCheck) btnCheck.addEventListener('click', triggerManualUpdateCheck);
    if (modal) {
        modal.addEventListener('click', (e) => {
            if (e.target === modal) closeUpdateModal();
        });
    }
    if (btnCopy) {
        btnCopy.addEventListener('click', async () => {
            const cmdEl = document.getElementById('updModalSshCmd');
            const iconCopy = document.getElementById('iconUpdateCopy');
            const iconCheck = document.getElementById('iconUpdateCopyCheck');
            if (!cmdEl) return;
            try {
                await navigator.clipboard.writeText(cmdEl.innerText);
                if (iconCopy) iconCopy.classList.add('hidden');
                if (iconCheck) iconCheck.classList.remove('hidden');
                setTimeout(() => {
                    if (iconCheck) iconCheck.classList.add('hidden');
                    if (iconCopy) iconCopy.classList.remove('hidden');
                }, 1500);
            } catch (_) {}
        });
    }
});