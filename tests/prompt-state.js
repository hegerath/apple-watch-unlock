import {tryUnlock} from '../gnome-extension/apple-watch-unlock@watch-unlock-linux/prompt-state.js';

function fixture() {
    const password = {mapped: true};
    const prompt = {mapped: true, visible: true, get_paint_opacity: () => 255};
    const auth = {
        _entryArea: {mapped: true},
        _passwordEntry: password,
        _entry: password,
        _userVerifier: {hasPendingMessages: false},
    };
    const dialog = {
        mapped: true, _promptBox: prompt, _activePage: prompt,
        _adjustment: {value: 1}, _authPrompt: auth,
    };
    const shield = {
        locked: true,
        _loginSession: {Active: true, get_object_path: () => '/session/1'},
        actor: {mapped: true},
        _longLightbox: {visible: false},
        _shortLightbox: {visible: false},
        _dialog: dialog,
        calls: 0,
        deactivate(animate) {
            if (animate)
                throw new Error('Unexpected animation');
            this.calls++;
        },
    };
    return {shield, mode: {currentMode: 'unlock-dialog', isGreeter: false},
        limits: {shouldLockSession: false}};
}

function attempt(f, path = '/session/1', seen = 10_000_000, now = 10_000_001, power = true,
    notBefore = 0) {
    return tryUnlock(f.shield, f.mode, f.limits, power, path, seen, now, notBefore);
}

const ok = fixture();
if (!attempt(ok) || ok.shield.calls !== 1)
    throw new Error('A visible prompt should unlock');

for (const modify of [
    f => (f.shield.locked = false),
    f => (f.shield._loginSession.Active = false),
    f => (f.mode.isGreeter = true),
    f => (f.limits.shouldLockSession = true),
    f => (f.shield._dialog._activePage = {}),
    f => (f.shield._dialog._adjustment.value = 0.9),
    f => (f.shield._dialog._promptBox.mapped = false),
    f => (f.shield._dialog._authPrompt._passwordEntry.mapped = false),
    f => (f.shield._dialog._authPrompt._userVerifier.hasPendingMessages = true),
    f => (f.shield._shortLightbox.visible = true),
]) {
    const f = fixture();
    modify(f);
    if (attempt(f) || f.shield.calls !== 0)
        throw new Error('An unavailable prompt must remain locked');
}

for (const [path, seen, now, power, notBefore] of [
    ['/session/other', 10_000_000, 10_000_001, true],
    ['/session/1', 10_000_000, 15_000_001, true],
    ['/session/1', 10_000_001, 10_000_000, true],
    ['/session/1', 10_000_000, 10_000_001, false],
    ['/session/1', 10_000_000, 10_000_001, true, 10_000_001],
]) {
    const f = fixture();
    if (attempt(f, path, seen, now, power, notBefore) || f.shield.calls !== 0)
        throw new Error('Invalid unlock request must remain locked');
}
