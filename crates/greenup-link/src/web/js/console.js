// Live Logs & Raw Command Console module
// Connects to SSE (/api/logs/stream) or falls back to polling /api/logs.
// Handles real-time rendering, filtering by type/level, search, and raw command prompt.

let logEntries = [];
let maxLogEntries = 500;
let isLogStreamPaused = false;
let userScrolledUp = false;
let currentLevelFilter = 'INFO';
let currentSearchTerm = '';
let commandHistory = [];
let commandHistoryIndex = -1;
let logEventSource = null;
let isStartingLogStream = false;
let lastLogFetchTimestamp = 0;
let isSendingCommand = false;
let consoleDomListenersAttached = false;
let sseReconnectTimer = null;
const seenLogIds = new Set();

const LOG_LEVEL_SEVERITY = {
    'TRACE': 1,
    'DEBUG': 2,
    'INFO': 3,
    'WARN': 4,
    'ERROR': 5
};

async function syncLogLevelFromServer() {
    if (!window.canReadData || !window.canReadData()) return;
    try {
        const res = await apiFetch('/api/logs/level');
        if (res.ok) {
            const data = await res.json();
            if (data && typeof data.max_console_logs === 'number') {
                maxLogEntries = data.max_console_logs;
                if (maxLogEntries === 0) {
                    logEntries = [];
                    seenLogIds.clear();
                    stopLogStream();
                } else if (logEntries.length > maxLogEntries) {
                    logEntries = logEntries.slice(-maxLogEntries);
                }
            }
            if (data && data.level) {
                const sLevel = data.level.toUpperCase();
                currentLevelFilter = sLevel;
                const levelSelect = document.getElementById('consoleLevelSelect');
                if (levelSelect) {
                    levelSelect.value = sLevel;
                }
                renderLogs();
            }
        }
    } catch (e) {
        console.warn('Could not sync log level from server:', e);
    }
}

function initConsole() {
    setupConsoleDomListeners();
    loadConsoleHistory();
}

function setDebugMode(enabled) {
    const visualizerPanel = document.getElementById('visualizerPanel');
    const consolePanel = document.getElementById('consolePanel');
    const toggleDebug = document.getElementById('toggleDebug');

    if (toggleDebug) toggleDebug.checked = enabled;
    localStorage.setItem('greenup_debug_mode', enabled ? 'true' : 'false');

    if (enabled) {
        if (visualizerPanel) visualizerPanel.classList.add('hidden');
        if (consolePanel) consolePanel.classList.remove('hidden');
        syncLogLevelFromServer();
        startLogStream();
    } else {
        if (consolePanel) consolePanel.classList.add('hidden');
        if (visualizerPanel) visualizerPanel.classList.remove('hidden');
        stopLogStream();
    }
}

function startLogStream() {
    if (logEventSource || isStartingLogStream || maxLogEntries === 0) return;
    if (!window.canReadData || !window.canReadData()) return;

    // If we already have log entries in memory, don't refetch the entire buffer; just reconnect SSE
    if (logEntries.length > 0) {
        renderLogs();
        connectSse();
        return;
    }

    isStartingLogStream = true;
    lastLogFetchTimestamp = Date.now();
    apiFetch('/api/logs')
        .then(res => res.ok ? res.json() : [])
        .then(logs => {
            if (Array.isArray(logs)) {
                logEntries = logs;
                seenLogIds.clear();
                for (const l of logs) {
                    if (l.id) seenLogIds.add(l.id);
                }
                renderLogs();
            }
            if (isStartingLogStream) {
                connectSse();
            }
        })
        .catch(err => {
            console.warn('Could not fetch /api/logs:', err);
            if (typeof handleServerOffline === 'function') {
                handleServerOffline();
            }
        })
        .finally(() => {
            isStartingLogStream = false;
        });
}

function connectSse() {
    if (!window.canReadData || !window.canReadData()) return;
    if (logEventSource) {
        logEventSource.close();
        logEventSource = null;
    }
    if (sseReconnectTimer) {
        clearTimeout(sseReconnectTimer);
        sseReconnectTimer = null;
    }
    try {
        logEventSource = new EventSource(buildAuthUrl('/api/logs/stream'));
        logEventSource.onmessage = function(event) {
            if (isLogStreamPaused) return;
            try {
                const entry = JSON.parse(event.data);
                addLogEntry(entry);
            } catch (e) {
                console.error('Error parsing log entry SSE:', e);
            }
        };
        logEventSource.onerror = function() {
            stopLogStream();
            // If the document is currently visible and console is open, schedule auto-reconnection
            if (document.visibilityState === 'visible') {
                const consolePanel = document.getElementById('consolePanel');
                if (consolePanel && !consolePanel.classList.contains('hidden')) {
                    if (sseReconnectTimer) clearTimeout(sseReconnectTimer);
                    sseReconnectTimer = setTimeout(() => {
                        refreshLogsAndReconnect();
                    }, 2500);
                }
            } else if (typeof handleServerOffline === 'function') {
                handleServerOffline();
            }
        };
    } catch (e) {
        console.warn('SSE not supported or connection error:', e);
    }
}

function stopLogStream() {
    isStartingLogStream = false;
    if (sseReconnectTimer) {
        clearTimeout(sseReconnectTimer);
        sseReconnectTimer = null;
    }
    if (logEventSource) {
        logEventSource.close();
        logEventSource = null;
    }
}

async function refreshConsoleLogs() {
    if (maxLogEntries === 0) return;
    if (!window.canReadData || !window.canReadData()) return;

    const btn = document.getElementById('btnConsoleRefresh');
    const icon = document.getElementById('iconConsoleRefresh');
    const spinStart = Date.now();
    if (btn) btn.disabled = true;
    if (icon) icon.classList.add('animate-spin', 'text-sky-400');

    lastLogFetchTimestamp = Date.now();
    try {
        const res = await apiFetch('/api/logs');
        if (res.ok) {
            const logs = await res.json();
            if (Array.isArray(logs)) {
                logEntries = logs;
                seenLogIds.clear();
                for (const l of logs) {
                    if (l && l.id) seenLogIds.add(l.id);
                }
                renderLogs();
            }
        }
        if (!logEventSource || logEventSource.readyState === EventSource.CLOSED) {
            connectSse();
        }
    } catch (err) {
        console.warn('Could not refresh /api/logs:', err);
    } finally {
        const remaining = Math.max(0, 600 - (Date.now() - spinStart));
        setTimeout(() => {
            if (icon) icon.classList.remove('animate-spin', 'text-sky-400');
            if (btn) btn.disabled = false;
        }, remaining);
    }
}

function refreshLogsAndReconnect() {
    if (maxLogEntries === 0) return;
    if (!window.canReadData || !window.canReadData()) return;
    const consolePanel = document.getElementById('consolePanel');
    if (!consolePanel || consolePanel.classList.contains('hidden')) return;

    // Debounce to prevent burst calls from concurrent visibilitychange + focus events
    const now = Date.now();
    if (now - lastLogFetchTimestamp < 2000) {
        if (!logEventSource || logEventSource.readyState === EventSource.CLOSED) {
            connectSse();
        }
        return;
    }
    lastLogFetchTimestamp = now;

    if (sseReconnectTimer) {
        clearTimeout(sseReconnectTimer);
        sseReconnectTimer = null;
    }

    // Catch up on logs missed while smartphone was asleep or tab backgrounded
    apiFetch('/api/logs')
        .then(res => res.ok ? res.json() : [])
        .then(logs => {
            if (Array.isArray(logs)) {
                let hasNew = false;
                for (const l of logs) {
                    if (l && l.id && !seenLogIds.has(l.id)) {
                        seenLogIds.add(l.id);
                        logEntries.push(l);
                        hasNew = true;
                    }
                }
                if (hasNew) {
                    if (logEntries.length > maxLogEntries) {
                        logEntries = logEntries.slice(-maxLogEntries);
                    }
                    renderLogs();
                }
            }
            if (!logEventSource || logEventSource.readyState === EventSource.CLOSED) {
                connectSse();
            }
        })
        .catch(() => {
            if (!logEventSource || logEventSource.readyState === EventSource.CLOSED) {
                connectSse();
            }
        });
}

function addLogEntry(entry) {
    if (entry && entry.id) {
        if (seenLogIds.has(entry.id)) {
            return;
        }
        seenLogIds.add(entry.id);
        if (seenLogIds.size > 1000) {
            const iter = seenLogIds.values();
            for (let i = 0; i < 200; i++) {
                const v = iter.next().value;
                if (v !== undefined) seenLogIds.delete(v);
            }
        }
    }

    logEntries.push(entry);
    if (logEntries.length > maxLogEntries) {
        logEntries.shift();
    }

    if (matchesFilter(entry)) {
        appendLogDom(entry);
        if (!isLogStreamPaused && !userScrolledUp) {
            scrollConsoleToBottom();
        }
    }
    updateLogCount();
}

function matchesFilter(entry) {
    if (currentLevelFilter) {
        const minSeverity = LOG_LEVEL_SEVERITY[currentLevelFilter] || 3;
        const entrySeverity = LOG_LEVEL_SEVERITY[entry.level] || 3;
        if (entrySeverity < minSeverity) return false;
    }
    if (currentSearchTerm) {
        const full = (entry.timestamp + " " + entry.category + " " + entry.level + " " + entry.message).toLowerCase();
        const orBranches = currentSearchTerm
            .split('|')
            .map(b => b.trim())
            .filter(Boolean);
        if (orBranches.length > 0) {
            const matched = orBranches.some(branch => {
                const andTerms = branch
                    .split('&')
                    .map(t => t.trim())
                    .filter(Boolean);
                return andTerms.length > 0 && andTerms.every(term => full.includes(term));
            });
            if (!matched) return false;
        }
    }
    return true;
}

function renderLogs() {
    const list = document.getElementById('consoleLogList');
    if (!list) return;
    list.innerHTML = '';
    const filtered = logEntries.filter(matchesFilter);
    const fragment = document.createDocumentFragment();
    for (const entry of filtered) {
        fragment.appendChild(createLogLineElement(entry));
    }
    list.appendChild(fragment);
    if (!userScrolledUp) {
        scrollConsoleToBottom();
    }
    updateLogCount();
}

function createLogLineElement(entry) {
    const line = document.createElement('div');
    line.className = 'console-line';

    // Time
    const timeSpan = document.createElement('span');
    timeSpan.className = 'console-time';
    timeSpan.textContent = entry.timestamp;
    line.appendChild(timeSpan);

    // Badge category
    const catSpan = document.createElement('span');
    catSpan.className = getCategoryBadgeClass(entry);
    let catDisplay = entry.category;
    if (catDisplay === 'SERIAL_TX' || catDisplay === 'TX1' || catDisplay === 'TX2') catDisplay = 'TX';
    else if (catDisplay === 'SERIAL_RX' || catDisplay === 'RX1' || catDisplay === 'RX2') catDisplay = 'RX';
    catSpan.textContent = `[${catDisplay}]`;
    line.appendChild(catSpan);

    // Side badge if dual station
    if (window.isDualStation && (entry.side === 1 || entry.side === 2)) {
        const sideSpan = document.createElement('span');
        sideSpan.className = entry.side === 2 ? 'console-badge-side2' : 'console-badge-side1';
        sideSpan.textContent = `[SIDE${entry.side}]`;
        line.appendChild(sideSpan);
    }

    // Message
    const msgSpan = document.createElement('span');
    msgSpan.className = getMessageClass(entry);
    const boltMatch = typeof entry.message === 'string' && entry.message.match(/^(\s*[▄█▀]+\s*)(.*)$/);
    if (boltMatch) {
        const boltSpan = document.createElement('span');
        boltSpan.className = 'text-sky-400';
        boltSpan.textContent = boltMatch[1];
        msgSpan.appendChild(boltSpan);
        if (boltMatch[2]) {
            msgSpan.appendChild(document.createTextNode(boltMatch[2]));
        }
    } else {
        msgSpan.textContent = entry.message;
    }
    line.appendChild(msgSpan);

    return line;
}

function appendLogDom(entry) {
    const list = document.getElementById('consoleLogList');
    if (!list) return;
    list.appendChild(createLogLineElement(entry));
    if (list.children.length > maxLogEntries) {
        list.removeChild(list.firstChild);
    }
}

function getCategoryBadgeClass(entry) {
    const cat = entry.category;
    const isSerial = cat === 'SERIAL_TX' || cat === 'SERIAL_RX' || cat === 'TX' || cat === 'RX' || cat === 'TX1' || cat === 'RX1' || cat === 'TX2' || cat === 'RX2';
    if (isSerial) {
        if (window.isDualStation) {
            return entry.side === 2 ? 'console-badge-side2' : 'console-badge-side1';
        } else {
            return (cat === 'SERIAL_TX' || cat === 'TX' || cat === 'TX1') ? 'console-badge-tx' : 'console-badge-rx';
        }
    }
    if (cat === 'API') return 'console-badge-api';
    if (cat === 'DEBUG' || cat === 'TRACE') return 'console-badge-dbg';
    if (cat === 'WARN') return 'console-badge-warn';
    if (cat === 'ERROR') return 'console-badge-err';
    return 'console-badge-sys';
}

function getMessageClass(entry) {
    if (entry.level === 'ERROR') return 'console-msg-err';
    if (entry.level === 'WARN') return 'console-msg-warn';
    const cat = entry.category;
    const isSerial = cat === 'SERIAL_TX' || cat === 'SERIAL_RX' || cat === 'TX' || cat === 'RX' || cat === 'TX1' || cat === 'RX1' || cat === 'TX2' || cat === 'RX2';
    if (isSerial) {
        if (window.isDualStation) {
            return entry.side === 2 ? 'console-msg-side2' : 'console-msg-side1';
        } else {
            return (cat === 'SERIAL_TX' || cat === 'TX' || cat === 'TX1') ? 'console-msg-tx' : 'console-msg-rx';
        }
    }
    if (cat === 'API') return 'console-msg-api';
    if (entry.level === 'DEBUG') return 'console-msg-dbg';
    return 'console-msg';
}

function scrollConsoleToBottom() {
    const container = document.getElementById('consoleScrollArea');
    if (container) {
        container.scrollTop = container.scrollHeight;
    }
}

function updateLogCount() {
    const countBadge = document.getElementById('consoleLogCount');
    if (countBadge) {
        countBadge.textContent = `${logEntries.length} logs`;
    }
}

function setupConsoleDomListeners() {
    if (consoleDomListenersAttached) return;
    consoleDomListenersAttached = true;

    // Toggle debug header switch
    const toggleDebug = document.getElementById('toggleDebug');
    if (toggleDebug) {
        toggleDebug.addEventListener('change', (e) => {
            setDebugMode(e.target.checked);
        });
    }

    // Scroll listener for detecting user scrolling up
    const scrollArea = document.getElementById('consoleScrollArea');
    if (scrollArea) {
        scrollArea.addEventListener('scroll', () => {
            const distanceFromBottom = scrollArea.scrollHeight - scrollArea.scrollTop - scrollArea.clientHeight;
            userScrolledUp = distanceFromBottom > 35;
        });
    }

    // Level dropdown with hybrid server synchronization
    const levelSelect = document.getElementById('consoleLevelSelect');
    if (levelSelect) {
        levelSelect.addEventListener('change', async (e) => {
            const selectedLevel = e.target.value;
            currentLevelFilter = selectedLevel;
            renderLogs();

            // Synchronize with server log level:
            // - If user selects TRACE, DEBUG, or INFO: update server level directly
            // - If user selects WARN or ERROR: ensure server stays at least at INFO
            //   (so disk files keep logging standard charging events)
            let serverTargetLevel = selectedLevel;
            if (selectedLevel === 'WARN' || selectedLevel === 'ERROR') {
                serverTargetLevel = 'INFO';
            }

            try {
                await apiFetch('/api/logs/level', {
                    method: 'POST',
                    headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify({ level: serverTargetLevel })
                });
            } catch (err) {
                console.warn('Failed to update server log level:', err);
            }
        });
    }

    // Search input
    const searchInput = document.getElementById('consoleSearchInput');
    if (searchInput) {
        searchInput.addEventListener('input', (e) => {
            currentSearchTerm = e.target.value.trim().toLowerCase();
            renderLogs();
        });
    }

    // Refresh logs button
    const btnRefresh = document.getElementById('btnConsoleRefresh');
    if (btnRefresh) {
        btnRefresh.addEventListener('click', refreshConsoleLogs);
    }

    // Copy visible logs button
    const btnCopy = document.getElementById('btnConsoleCopy');
    if (btnCopy) {
        btnCopy.addEventListener('click', copyVisibleLogs);
    }

    // Export active log file button
    const btnExport = document.getElementById('btnConsoleExport');
    if (btnExport) {
        btnExport.addEventListener('click', () => {
            if (window.isAuthRequired && !window.isAuthenticated) {
                if (typeof showAuthModal === 'function') showAuthModal(false);
                return;
            }
            window.location.href = buildAuthUrl('/api/logs/export');
        });
    }

    // Clear logs button
    const btnClear = document.getElementById('btnConsoleClear');
    if (btnClear) {
        btnClear.addEventListener('click', () => {
            logEntries = [];
            seenLogIds.clear();
            renderLogs();
        });
    }

    // Pause/Resume autoscroll button
    const btnPause = document.getElementById('btnConsolePause');
    if (btnPause) {
        btnPause.addEventListener('click', () => {
            isLogStreamPaused = !isLogStreamPaused;
            btnPause.classList.toggle('active', isLogStreamPaused);
            const iconPause = document.getElementById('consoleIconPause');
            const iconPlay = document.getElementById('consoleIconPlay');
            if (iconPause && iconPlay) {
                iconPause.classList.toggle('hidden', isLogStreamPaused);
                iconPlay.classList.toggle('hidden', !isLogStreamPaused);
            }
            if (!isLogStreamPaused) {
                userScrolledUp = false;
                scrollConsoleToBottom();
            }
        });
    }

    // Raw prompt send
    const RAW_CMD_REGEX = /^[a-zA-Z0-9:?]{1,20}$/;
    const btnSend = document.getElementById('btnConsoleSend');
    const inputPrompt = document.getElementById('consoleCommandInput');
    if (btnSend && inputPrompt) {
        const sendCmd = () => {
            if (isSendingCommand) return;
            const raw = inputPrompt.value.trim();
            if (!raw) return;
            const feedback = document.getElementById('consoleCommandFeedback');
            if (!RAW_CMD_REGEX.test(raw)) {
                if (feedback) {
                    feedback.textContent = t('console.invalid_cmd_format');
                    feedback.className = 'text-[10px] font-mono text-rose-400';
                }
                return;
            }
            sendCommandRaw(raw);
            addCommandToHistory(raw);
            inputPrompt.value = '';
        };

        btnSend.addEventListener('click', sendCmd);
        inputPrompt.addEventListener('keydown', (e) => {
            if (e.key === 'Enter') {
                if (e.repeat) return;
                e.preventDefault();
                sendCmd();
            } else if (e.key === 'ArrowUp') {
                e.preventDefault();
                navigateHistory(-1, inputPrompt);
            } else if (e.key === 'ArrowDown') {
                e.preventDefault();
                navigateHistory(1, inputPrompt);
            }
        });
    }

    // Automatic reconnection & log catch-up when phone wakes up or browser tab becomes visible
    document.addEventListener('visibilitychange', () => {
        if (document.visibilityState === 'visible') {
            refreshLogsAndReconnect();
        }
    });
    window.addEventListener('focus', () => {
        refreshLogsAndReconnect();
    });
}

function sendCommandRaw(cmd) {
    if (window.isAuthRequired && !window.isAuthenticated) {
        if (typeof showAuthModal === 'function') showAuthModal(false);
        return;
    }
    if (isSendingCommand) return;
    isSendingCommand = true;

    const btnSend = document.getElementById('btnConsoleSend');
    if (btnSend) btnSend.disabled = true;

    const feedback = document.getElementById('consoleCommandFeedback');
    if (feedback) {
        feedback.textContent = `${t('console.sending')}${cmd}...`;
        feedback.className = 'text-[10px] font-mono text-sky-400';
    }

    let cmdUrl = '/api/command';
    if (window.isDualStation && window.currentSide) {
        cmdUrl += `?side=${window.currentSide}`;
    }

    apiFetch(cmdUrl, {
        method: 'POST',
        headers: { 'Content-Type': 'text/plain' },
        body: cmd
    })
    .then(async res => {
        const data = await res.json().catch(() => ({}));
        if (res.ok) {
            if (feedback) {
                feedback.textContent = `OK: ${data.message || t('console.cmd_sent')}`;
                feedback.className = 'text-[10px] font-mono text-emerald-400';
                setTimeout(() => { if (feedback.textContent.startsWith('OK:')) feedback.textContent = ''; }, 3000);
            }
        } else {
            if (feedback) {
                feedback.textContent = `Error: ${data.error || res.statusText}`;
                feedback.className = 'text-[10px] font-mono text-rose-400';
            }
        }
    })
    .catch(err => {
        if (feedback) {
            feedback.textContent = `Error: ${err.message}`;
            feedback.className = 'text-[10px] font-mono text-rose-400';
        }
    })
    .finally(() => {
        isSendingCommand = false;
        if (btnSend) btnSend.disabled = false;
    });
}

function loadConsoleHistory() {
    try {
        const saved = localStorage.getItem('greenup_cmd_history');
        if (saved) commandHistory = JSON.parse(saved);
    } catch (_) {}
}

function addCommandToHistory(cmd) {
    if (commandHistory[commandHistory.length - 1] !== cmd) {
        commandHistory.push(cmd);
        if (commandHistory.length > 50) commandHistory.shift();
        localStorage.setItem('greenup_cmd_history', JSON.stringify(commandHistory));
    }
    commandHistoryIndex = commandHistory.length;
}

function navigateHistory(direction, input) {
    if (commandHistory.length === 0) return;
    commandHistoryIndex += direction;
    if (commandHistoryIndex < 0) commandHistoryIndex = 0;
    if (commandHistoryIndex >= commandHistory.length) {
        commandHistoryIndex = commandHistory.length;
        input.value = '';
        return;
    }
    input.value = commandHistory[commandHistoryIndex];
}

function copyVisibleLogs() {
    const visibleEntries = logEntries.filter(matchesFilter);
    if (visibleEntries.length === 0) {
        showCopyFeedback(false);
        return;
    }
    const textToCopy = visibleEntries.map(e => {
        let catDisplay = e.category;
        if (catDisplay === 'SERIAL_TX' || catDisplay === 'TX1' || catDisplay === 'TX2') catDisplay = 'TX';
        else if (catDisplay === 'SERIAL_RX' || catDisplay === 'RX1' || catDisplay === 'RX2') catDisplay = 'RX';
        const sideTag = (window.isDualStation && (e.side === 1 || e.side === 2)) ? ` [SIDE${e.side}]` : '';
        return `[${e.timestamp}] [${e.level}] [${catDisplay}${sideTag}] ${e.message}`;
    }).join('\n');

    if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(textToCopy)
            .then(() => showCopyFeedback(true))
            .catch(() => fallbackCopy(textToCopy));
    } else {
        fallbackCopy(textToCopy);
    }
}

function fallbackCopy(text) {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.focus();
    ta.select();
    try {
        const ok = document.execCommand('copy');
        showCopyFeedback(ok);
    } catch (e) {
        console.error('Failed to copy', e);
        showCopyFeedback(false);
    }
    document.body.removeChild(ta);
}

function showCopyFeedback(success) {
    const iconCopy = document.getElementById('iconCopy');
    const iconCheck = document.getElementById('iconCopyCheck');
    const btn = document.getElementById('btnConsoleCopy');
    if (!iconCopy || !iconCheck || !btn) return;

    if (success) {
        iconCopy.classList.add('hidden');
        iconCheck.classList.remove('hidden');
        btn.classList.add('border-emerald-500/50');
        setTimeout(() => {
            iconCopy.classList.remove('hidden');
            iconCheck.classList.add('hidden');
            btn.classList.remove('border-emerald-500/50');
        }, 1500);
    }
}