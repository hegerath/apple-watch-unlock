import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import {authorize, callDBus} from '../gnome-extension/apple-watch-unlock@watch-unlock-linux/authorization.js';
import {PromptBridge} from '../gnome-extension/apple-watch-unlock@watch-unlock-linux/bridge.js';

const connection = Gio.DBus.session;
const credentials = new Gio.Credentials();
const pid = credentials.get_unix_pid();
const uid = credentials.get_unix_user();
let servicePid = pid;
let serviceState = 'active';

async function call(destination, path, iface, method, parameters, signature) {
    return callDBus(connection, destination, path, iface, method, parameters, signature);
}

for (const name of ['org.gnome.Shell', 'org.freedesktop.systemd1', 'org.gnome.Mutter.DisplayConfig']) {
    const [result] = await call('org.freedesktop.DBus', '/org/freedesktop/DBus',
        'org.freedesktop.DBus', 'RequestName', new GLib.Variant('(su)', [name, 0]), '(u)');
    if (result !== 1)
        throw new Error(`Could not acquire ${name}`);
}

const manager = Gio.DBusExportedObject.wrapJSObject(
    '<node><interface name="org.freedesktop.systemd1.Manager">' +
    '<method name="GetUnit"><arg type="s" direction="in"/>' +
    '<arg type="o" direction="out"/></method></interface></node>',
    {GetUnit: () => '/org/freedesktop/systemd1/unit/watch'});
const service = Gio.DBusExportedObject.wrapJSObject(
    '<node><interface name="org.freedesktop.systemd1.Service">' +
    '<property name="MainPID" type="u" access="read"/></interface></node>',
    {get MainPID() { return servicePid; }});
const unit = Gio.DBusExportedObject.wrapJSObject(
    '<node><interface name="org.freedesktop.systemd1.Unit">' +
    '<property name="ActiveState" type="s" access="read"/></interface></node>',
    {get ActiveState() { return serviceState; }});
manager.export(connection, '/org/freedesktop/systemd1');
service.export(connection, '/org/freedesktop/systemd1/unit/watch');
unit.export(connection, '/org/freedesktop/systemd1/unit/watch');

const sender = connection.get_unique_name();
await authorize(call, sender, sender, uid);
for (const invalid of ['pid', 'state']) {
    servicePid = invalid === 'pid' ? pid + 1 : pid;
    serviceState = invalid === 'state' ? 'inactive' : 'active';
    let rejected = false;
    try {
        await authorize(call, sender, sender, uid);
    } catch {
        rejected = true;
    }
    if (!rejected)
        throw new Error(`Unauthorized ${invalid} was accepted`);
}

servicePid = pid;
serviceState = 'active';
let powerMode = 0;
const display = Gio.DBusExportedObject.wrapJSObject(
    '<node><interface name="org.gnome.Mutter.DisplayConfig">' +
    '<property name="PowerSaveMode" type="i" access="read"/></interface></node>',
    {get PowerSaveMode() { return powerMode; }});
display.export(connection, '/org/gnome/Mutter/DisplayConfig');

function signals() {
    return {
        callback: null,
        connect(_signal, callback) { this.callback = callback; return 1; },
        disconnect() { this.callback = null; },
        emit(value) { this.callback(this, value); },
    };
}
const loginManager = signals();
const monitor = signals();
const password = {mapped: true};
const prompt = {mapped: true, visible: true, get_paint_opacity: () => 255};
const dialog = {
    mapped: true, _promptBox: prompt, _activePage: prompt, _adjustment: {value: 1},
    _authPrompt: {_entryArea: {mapped: true}, _passwordEntry: password, _entry: password,
        _userVerifier: {hasPendingMessages: false}},
};
const shield = {
    locked: true, _loginManager: loginManager,
    _loginSession: {Active: true, get_object_path: () => '/session/own'},
    actor: {mapped: true}, _longLightbox: {visible: false}, _shortLightbox: {visible: false},
    _dialog: dialog, calls: 0,
    deactivate() { this.calls++; },
};
const main = {screenShield: shield, sessionMode: {currentMode: 'unlock-dialog', isGreeter: false},
    timeLimitsManager: {shouldLockSession: false}};
const bridge = new PromptBridge(main, {get_monitor_manager: () => monitor}, uid, connection);
bridge.enable();

async function request(path = '/session/own', seen = GLib.get_monotonic_time()) {
    const [result] = await call(sender, '/org/watchunlock/Prompt', 'org.watchunlock.Prompt1',
        'RequestUnlock', new GLib.Variant('(st)', [path, seen]), '(b)');
    return result;
}

if (await request('/session/other') || shield.calls !== 0)
    throw new Error('Another session must not unlock');
dialog._activePage = {};
if (await request() || shield.calls !== 0)
    throw new Error('The lock screen must not unlock before the prompt');
dialog._activePage = prompt;
if (!await request() || shield.calls !== 1)
    throw new Error('An authorized visible prompt should unlock');
servicePid = pid + 1;
let denied = false;
try {
    await request();
} catch {
    denied = true;
}
if (!denied || shield.calls !== 1)
    throw new Error('An unauthorized sender must not unlock');
servicePid = pid;
await call('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
    'ReleaseName', new GLib.Variant('(s)', ['org.gnome.Mutter.DisplayConfig']), '(u)');
const imposter = Gio.DBusConnection.new_for_address_sync(
    GLib.getenv('DBUS_SESSION_BUS_ADDRESS'),
    Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION,
    null, null);
await callDBus(imposter, 'org.freedesktop.DBus', '/org/freedesktop/DBus',
    'org.freedesktop.DBus', 'RequestName',
    new GLib.Variant('(su)', ['org.gnome.Mutter.DisplayConfig', 0]), '(u)');
denied = false;
try {
    await request();
} catch {
    denied = true;
}
if (!denied || shield.calls !== 1)
    throw new Error('A different display service must not authorize unlocking');
await callDBus(imposter, 'org.freedesktop.DBus', '/org/freedesktop/DBus',
    'org.freedesktop.DBus', 'ReleaseName',
    new GLib.Variant('(s)', ['org.gnome.Mutter.DisplayConfig']), '(u)');
imposter.close_sync(null);
await call('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
    'RequestName', new GLib.Variant('(su)', ['org.gnome.Mutter.DisplayConfig', 0]), '(u)');
powerMode = 3;
monitor.emit();
if (await request() || shield.calls !== 1)
    throw new Error('A powered-off screen must not unlock');
powerMode = 0;
monitor.emit();
loginManager.emit(true);
if (await request() || shield.calls !== 1)
    throw new Error('A sleeping session must not unlock');
const beforeResume = GLib.get_monotonic_time() - 1;
loginManager.emit(false);
if (await request('/session/own', beforeResume) || shield.calls !== 1)
    throw new Error('An observation from before resume must not unlock');
if (!await request() || shield.calls !== 2)
    throw new Error('A fresh observation after resume should unlock');
bridge.disable();
denied = false;
try {
    await request();
} catch {
    denied = true;
}
if (!denied || shield.calls !== 2)
    throw new Error('A disabled extension must not unlock');

display.unexport();
unit.unexport();
service.unexport();
manager.unexport();
