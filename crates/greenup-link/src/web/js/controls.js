// User controls: Enable/Disable & Pause/Resume buttons, current slider, panel locking.

function lockControls() {
    isActionPending = true;
    controlsPanel.classList.add('opacity-50', 'pointer-events-none');
}

function unlockControls() {
    isActionPending = false;
    controlsPanel.classList.remove('opacity-50', 'pointer-events-none');
    // Let polling restore state properly
}

function updateControlButtons(charge_authorized) {
    const iconEnable = document.getElementById('iconEnable');
    const iconDisable = document.getElementById('iconDisable');
    const lblEnableDisable = document.getElementById('lblEnableDisable');

    if (isActionPending) {
        btnEnableDisable.classList.add('opacity-50', 'pointer-events-none');
        if (btnStandalone) btnStandalone.classList.add('opacity-50', 'pointer-events-none');
    } else {
        btnEnableDisable.classList.remove('opacity-50', 'pointer-events-none');
        if (btnStandalone) btnStandalone.classList.remove('opacity-50', 'pointer-events-none');
    }

    if (charge_authorized) {
        iconEnable.classList.add('hidden');
        iconDisable.classList.remove('hidden');
        lblEnableDisable.innerText = t('controls.disable');
        btnEnableDisable.classList.replace('bg-emerald-500', 'bg-rose-500');
        btnEnableDisable.classList.replace('hover:bg-emerald-400', 'hover:bg-rose-400');
        btnEnableDisable.classList.replace('text-emerald-950', 'text-white');
        btnEnableDisable.classList.replace('shadow-[0_0_20px_rgba(16,185,129,0.2)]', 'shadow-[0_0_20px_rgba(244,63,94,0.2)]');
        btnEnableDisable.classList.replace('hover:shadow-[0_0_25px_rgba(16,185,129,0.4)]', 'hover:shadow-[0_0_25px_rgba(244,63,94,0.4)]');
    } else {
        iconDisable.classList.add('hidden');
        iconEnable.classList.remove('hidden');
        lblEnableDisable.innerText = t('controls.enable');
        btnEnableDisable.classList.replace('bg-rose-500', 'bg-emerald-500');
        btnEnableDisable.classList.replace('hover:bg-rose-400', 'hover:bg-emerald-400');
        btnEnableDisable.classList.replace('text-white', 'text-emerald-950');
        btnEnableDisable.classList.replace('shadow-[0_0_20px_rgba(244,63,94,0.2)]', 'shadow-[0_0_20px_rgba(16,185,129,0.2)]');
        btnEnableDisable.classList.replace('hover:shadow-[0_0_25px_rgba(244,63,94,0.4)]', 'hover:shadow-[0_0_25px_rgba(16,185,129,0.4)]');
    }
}

function updateSliderBounds(minAmps, maxAmps, isCustomFloat = false) {
    const minVal = Number.isFinite(Number(minAmps)) ? Number(minAmps) : 7;
    const maxVal = Number.isFinite(Number(maxAmps)) ? Number(maxAmps) : 32;
    const stepVal = isCustomFloat ? '0.1' : '1';

    if (slider) {
        if (slider.min !== String(minVal)) slider.min = String(minVal);
        if (slider.max !== String(maxVal)) slider.max = String(maxVal);
        if (slider.step !== stepVal) slider.step = stepVal;

        if (!isDraggingSlider) {
            const cur = Number(slider.value);
            if (Number.isFinite(cur)) {
                if (cur < minVal) slider.value = String(minVal);
                else if (cur > maxVal) slider.value = String(maxVal);
            }
        }
    }

    const lblMin = document.getElementById('lblSliderMin');
    const lblMax = document.getElementById('lblSliderMax');
    if (lblMin) lblMin.innerText = `MIN ${minVal}A`;
    if (lblMax) lblMax.innerText = `MAX ${maxVal}A`;
}
window.updateSliderBounds = updateSliderBounds;

function updateAppliedLimitBadge(appliedAmps, setpointAmps) {
    const box = document.getElementById('boxAppliedValue');
    const lbl = document.getElementById('lblAppliedLimit');
    if (!box || !lbl) return;

    if (!window.isUsbConnected || appliedAmps == null) {
        lbl.innerText = '--';
        box.className = 'limit-badge-applied slider-disabled';
        lbl.className = 'slider-disabled';
        return;
    }

    const applied = Number(appliedAmps);
    const setpoint = Number(setpointAmps);
    lbl.innerText = `${applied} A`;

    const tooltipBase = (typeof t === 'function' ? t('controls.applied_limit_tooltip') : 'Consigne réellement appliquée par la borne (CC)') || 'Consigne réellement appliquée par la borne (CC)';
    box.title = `${tooltipBase} : ${applied} A`;

    box.className = 'limit-badge-applied';
    lbl.className = '';
    if (window.isSnifferMode) {
        box.classList.add('slider-disabled');
        lbl.classList.add('slider-disabled');
    }
    if (applied === setpoint) {
        box.classList.add('state-equal');
    } else if (applied < setpoint) {
        box.classList.add('state-lower');
    } else {
        box.classList.add('state-higher');
    }
}
window.updateAppliedLimitBadge = updateAppliedLimitBadge;

function updateControlsForMode(isSniffer) {
    const notice = typeof t === 'function' ? t('controls.local_mode_notice') : "Commandes verrouillées : mode Sniffer actif (écoute seule)";
    const sliderBox = document.getElementById('sliderBox');
    const boxSliderValue = document.getElementById('boxSliderValue');
    const lblSlider = document.getElementById('lblSlider');
    const boxAppliedValue = document.getElementById('boxAppliedValue');
    const lblAppliedLimit = document.getElementById('lblAppliedLimit');
    const btnInit = document.getElementById('btnSerialInit');
    const btnReset = document.getElementById('btnSerialReset');
    const btToggle = document.getElementById('btToggle');
    const btnTic = document.getElementById('btnRefreshTicConfig');

    if (isSniffer) {
        if (slider) slider.disabled = true;
        if (sliderBox) sliderBox.classList.add('slider-disabled');
        if (boxSliderValue) boxSliderValue.classList.add('slider-disabled');
        if (lblSlider) lblSlider.classList.add('slider-disabled');
        if (boxAppliedValue) boxAppliedValue.classList.add('slider-disabled');
        if (lblAppliedLimit) lblAppliedLimit.classList.add('slider-disabled');
        if (btnEnableDisable) {
            btnEnableDisable.disabled = true;
            btnEnableDisable.title = notice;
        }
        if (btnStandalone) {
            btnStandalone.disabled = true;
            btnStandalone.title = notice;
        }
        if (controlsPanel) {
            controlsPanel.classList.add('mode-passive');
        }
        if (btnInit) btnInit.disabled = true;
        if (btnReset) btnReset.disabled = true;
        if (btToggle) btToggle.disabled = true;
        if (btnTic) btnTic.disabled = true;
    } else {
        if (slider && window.isUsbConnected) slider.disabled = false;
        if (sliderBox) sliderBox.classList.remove('slider-disabled');
        if (boxSliderValue) boxSliderValue.classList.remove('slider-disabled');
        if (lblSlider) lblSlider.classList.remove('slider-disabled');
        if (boxAppliedValue) boxAppliedValue.classList.remove('slider-disabled');
        if (lblAppliedLimit) lblAppliedLimit.classList.remove('slider-disabled');
        if (btnEnableDisable && window.isUsbConnected) {
            btnEnableDisable.disabled = false;
            btnEnableDisable.removeAttribute('title');
        }
        if (btnStandalone && window.isUsbConnected) {
            btnStandalone.disabled = false;
            btnStandalone.title = typeof t === 'function' ? t('controls.standalone_tooltip') : "Charge autonome : réinitialise tous les blocages et forçages de charge";
        }
        if (controlsPanel && window.isUsbConnected && !isActionPending) {
            controlsPanel.classList.remove('mode-passive');
            controlsPanel.classList.remove('opacity-75');
        }
        if (btnInit) btnInit.disabled = false;
        if (btnReset) btnReset.disabled = false;
        if (btToggle) btToggle.disabled = false;
        if (btnTic && window.stationHasTic !== false) btnTic.disabled = false;
    }
}

btnEnableDisable.addEventListener('click', () => {
    if (window.isSnifferMode) return;
    sendPostAction('/api/charge', { action: window.lastChargeAuthorized ? 'disable' : 'enable' });
});

if (btnStandalone) {
    btnStandalone.addEventListener('click', () => {
        if (window.isSnifferMode) return;
        sendPostAction('/api/charge', { action: 'standalone' });
    });
}

slider.addEventListener('mousedown', () => isDraggingSlider = true);
slider.addEventListener('mouseup', () => isDraggingSlider = false);
slider.addEventListener('touchstart', () => isDraggingSlider = true);
slider.addEventListener('touchend', () => isDraggingSlider = false);

slider.addEventListener('input', (e) => {
    lblSlider.innerText = e.target.value + " A";
    if (window.lastAppliedLimitAmps != null) {
        updateAppliedLimitBadge(window.lastAppliedLimitAmps, Number(e.target.value));
    }
});
slider.addEventListener('change', (e) => {
    if (window.isSnifferMode) return;
    sendPostAction('/api/current/' + e.target.value);
});
