import Gio from 'gi://Gio';
import Shell from 'gi://Shell';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {PromptBridge} from './bridge.js';

export default class AppleWatchUnlockExtension extends Extension {
    enable() {
        this._bridge = new PromptBridge(
            Main, global.backend, Shell.util_get_uid(), Gio.DBus.session);
        this._bridge.enable();
    }

    disable() {
        this._bridge?.disable();
        this._bridge = null;
    }
}
