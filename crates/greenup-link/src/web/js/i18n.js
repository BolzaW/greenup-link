// Internationalization: loads /locales/{lang}.json and translates [data-i18n] elements.

let currentTranslations = {};
const t = (key, fallback) => {
    const val = key.split('.').reduce((obj, k) => (obj || {})[k], currentTranslations);
    return val !== undefined ? val : (fallback !== undefined ? fallback : key);
};
window.t = t;

async function setLanguage(lang) {
    try {
        const response = await fetch('/locales/' + lang + '.json');
        currentTranslations = await response.json();
        localStorage.setItem('prefLang', lang);
        document.documentElement.lang = lang;

        document.querySelectorAll('[data-i18n]').forEach(el => {
            const translation = t(el.getAttribute('data-i18n'));
            if (translation && translation !== el.getAttribute('data-i18n')) el.innerText = translation;
        });

        document.querySelectorAll('[data-i18n-title]').forEach(el => {
            const translation = t(el.getAttribute('data-i18n-title'));
            if (translation && translation !== el.getAttribute('data-i18n-title')) el.title = translation;
        });

        document.querySelectorAll('[data-i18n-placeholder]').forEach(el => {
            const translation = t(el.getAttribute('data-i18n-placeholder'));
            if (translation && translation !== el.getAttribute('data-i18n-placeholder')) el.placeholder = translation;
        });

        document.querySelectorAll('[data-i18n-aria]').forEach(el => {
            const translation = t(el.getAttribute('data-i18n-aria'));
            if (translation && translation !== el.getAttribute('data-i18n-aria')) el.setAttribute('aria-label', translation);
        });

        if (lastReportedTicMode) updateLinky(lastReportedTicMode);
        if (typeof updateSystemModesUi === 'function') updateSystemModesUi(window.isSnifferMode, window.isKioskMode);
        window.lastVisualState = null; // force visual update on next poll
        if (typeof updateLogoutButton === 'function') updateLogoutButton();
        if (typeof updateSessionsDropdown === 'function') updateSessionsDropdown(false);
        if (typeof renderEnergyCard === 'function') renderEnergyCard(window.lastConnector || null);
        if (typeof renderVoltageCard === 'function') renderVoltageCard(window.lastStation || null, window.lastConnector || null);
        if (typeof renderCurrentCard === 'function') renderCurrentCard(window.lastStation || null, window.lastConnector || null);
    } catch(err) { console.error('Failed to load translations', err); }
}

document.getElementById('langSelector').addEventListener('change', (e) => {
    setLanguage(e.target.value).then(() => {
        if (typeof fetchTelemetry === 'function') fetchTelemetry();
    });
});
