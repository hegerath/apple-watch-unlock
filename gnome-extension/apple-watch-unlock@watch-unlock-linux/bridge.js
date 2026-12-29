import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import {authorize, callDBus} from './authorization.js';
import {tryUnlock} from './prompt-state.js';

const IFACE = `<node>
  <interface name="org.watchunlock.Prompt1">
    <method name="RequestUnlock">
      <arg type="s" direction="in" name="session_path"/>
      <arg type="t" direction="in" name="observation_usec"/>
      <arg type="b" direction="out" name="unlocked"/>
    </method>
  </interface>
</node>`;

export class PromptBridge {
    constructor(main, backend, uid, connection) {
        this._main = main;
        this._backend = backend;
        this._uid = uid;
        this._connection = connection;
    }

    enable() {
        this._enabled = true;
        this._powerGeneration = (this._powerGeneration ?? 0) + 1;
        this._powerOn = false;
        this._notBefore = GLib.get_monotonic_time();
        this._sleeping = false;
        try {
            this._enable();
        } catch (error) {
            this.disable();
            throw error;
        }
    }

    _enable() {
        this._loginManager = this._main.screenShield._loginManager;
        this._sleepSignal = this._loginManager.connect('prepare-for-sleep', (_manager, sleeping) => {
            this._sleeping = sleeping;
            this._notBefore = GLib.get_monotonic_time();
        });
        this._monitor = this._backend.get_monitor_manager();
        this._powerSignal = this._monitor.connect('power-save-mode-changed', () => {
            this._powerGeneration++;
            this._powerOn = false;
            this._refreshPower().catch(console.error);
        });
        this._displayOwnerSignal = this._connection.signal_subscribe(
            'org.freedesktop.DBus', 'org.freedesktop.DBus', 'NameOwnerChanged',
            '/org/freedesktop/DBus', 'org.gnome.Mutter.DisplayConfig',
            Gio.DBusSignalFlags.NONE, () => {
                this._powerGeneration++;
                this._powerOn = false;
            });
        this._service = Gio.DBusExportedObject.wrapJSObject(IFACE, {
            RequestUnlockAsync: async ([path, seen], invocation) => {
                try {
                    if (!this._powerOn)
                        await this._refreshPower();
                    await authorize(this._call.bind(this), invocation.get_sender(),
                        this._connection.get_unique_name(), this._uid);
                    const unlocked = this._enabled && !this._sleeping && tryUnlock(
                        this._main.screenShield, this._main.sessionMode,
                        this._main.timeLimitsManager, this._powerOn, path, seen,
                        GLib.get_monotonic_time(), this._notBefore);
                    invocation.return_value(new GLib.Variant('(b)', [unlocked]));
                } catch (error) {
                    invocation.return_dbus_error('org.watchunlock.Error.Unavailable', error.message);
                }
            },
        });
        this._service.export(this._connection, '/org/watchunlock/Prompt');
        this._refreshPower().catch(console.error);
    }

    disable() {
        this._enabled = false;
        this._powerGeneration++;
        this._powerOn = false;
        if (this._sleepSignal)
            this._loginManager.disconnect(this._sleepSignal);
        this._sleepSignal = 0;
        this._loginManager = null;
        if (this._powerSignal)
            this._monitor.disconnect(this._powerSignal);
        this._powerSignal = 0;
        this._monitor = null;
        if (this._displayOwnerSignal)
            this._connection.signal_unsubscribe(this._displayOwnerSignal);
        this._displayOwnerSignal = 0;
        this._service?.unexport();
        this._service = null;
    }

    async _call(destination, path, iface, method, parameters, signature) {
        return callDBus(this._connection, destination, path, iface, method, parameters, signature);
    }

    async _refreshPower() {
        const generation = this._powerGeneration;
        const [owner] = await this._call(
            'org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus',
            'GetNameOwner', new GLib.Variant('(s)', ['org.gnome.Mutter.DisplayConfig']), '(s)');
        if (owner !== this._connection.get_unique_name())
            throw new Error('Display configuration does not belong to GNOME Shell');
        const [value] = await this._call(
            owner, '/org/gnome/Mutter/DisplayConfig',
            'org.freedesktop.DBus.Properties', 'Get',
            new GLib.Variant('(ss)', ['org.gnome.Mutter.DisplayConfig', 'PowerSaveMode']),
            '(v)');
        if (this._enabled && this._powerGeneration === generation)
            this._powerOn = value.deepUnpack() === 0;
    }
}
