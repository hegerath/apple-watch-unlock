export function promptState(shield, sessionMode, timeLimits) {
    const dialog = shield?._dialog;
    const prompt = dialog?._promptBox;
    const path = shield?._loginSession?.get_object_path();
    const auth = dialog?._authPrompt;

    const ready = shield?.locked === true &&
    shield._loginSession?.Active === true &&
        sessionMode?.currentMode === 'unlock-dialog' &&
        sessionMode?.isGreeter === false &&
        timeLimits?.shouldLockSession === false &&
        shield.actor?.mapped === true &&
        shield._longLightbox?.visible === false &&
        shield._shortLightbox?.visible === false &&
        dialog?.mapped === true &&
        prompt?.mapped === true &&
        prompt.visible === true &&
        prompt.get_paint_opacity() === 255 &&
        dialog._activePage === prompt &&
        dialog._adjustment?.value === 1 &&
        auth?._entryArea?.mapped === true &&
        auth._passwordEntry?.mapped === true &&
        auth._entry === auth._passwordEntry &&
        auth._userVerifier?.hasPendingMessages === false &&
        typeof path === 'string' && path.startsWith('/');
    return [ready, typeof path === 'string' ? path : ''];
}

export function tryUnlock(shield, sessionMode, timeLimits, powerOn, path, seen, now, notBefore) {
    const [ready, ownPath] = promptState(shield, sessionMode, timeLimits);
    const age = now - seen;
    if (!powerOn || !ready || path !== ownPath || !Number.isSafeInteger(seen) ||
        !Number.isSafeInteger(now) || !Number.isSafeInteger(notBefore) ||
        age < 0 || age > 5_000_000 || seen < notBefore)
        return false;
    shield.deactivate(false);
    return true;
}
