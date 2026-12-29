import GLib from 'gi://GLib';
import {authorize} from '../gnome-extension/apple-watch-unlock@watch-unlock-linux/authorization.js';

function mock(overrides = {}) {
    const values = {
        owner: ':1.1', uid: 1000, pid: 123, mainPid: 123,
        state: 'active', currentPid: 123, ...overrides,
    };
    let pidCalls = 0;
    return async (_destination, _path, _iface, method, parameters) => {
        switch (method) {
        case 'GetNameOwner': return [values.owner];
        case 'GetConnectionUnixUser': return [values.uid];
        case 'GetConnectionUnixProcessID': return [pidCalls++ ? values.currentPid : values.pid];
        case 'GetUnit': return ['/unit/watch'];
        case 'Get': {
            const [, property] = parameters.deepUnpack();
            return property === 'MainPID'
                ? [new GLib.Variant('u', values.mainPid)]
                : [new GLib.Variant('s', values.state)];
        }
        default: throw new Error(`Unexpected method ${method}`);
        }
    };
}

await authorize(mock(), ':1.2', ':1.1', 1000);
for (const invalid of [
    {owner: ':1.3'}, {uid: 1001}, {pid: 0}, {mainPid: 456},
    {state: 'inactive'}, {currentPid: 456},
]) {
    let rejected = false;
    try {
        await authorize(mock(invalid), ':1.2', ':1.1', 1000);
    } catch {
        rejected = true;
    }
    if (!rejected)
        throw new Error('Unauthorized request was accepted');
}
