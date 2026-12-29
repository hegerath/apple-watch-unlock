import GLib from 'gi://GLib';
import Gio from 'gi://Gio';

export async function callDBus(connection, destination, path, iface, method, parameters, signature) {
    const reply = await new Promise((resolve, reject) => {
        connection.call(destination, path, iface, method, parameters,
            new GLib.VariantType(signature), Gio.DBusCallFlags.NONE, 1500, null,
            (source, result) => {
                try {
                    resolve(source.call_finish(result));
                } catch (error) {
                    reject(error);
                }
            });
    });
    return reply.deepUnpack();
}

export async function authorize(call, sender, ownName, expectedUid) {
    const bus = 'org.freedesktop.DBus';
    const busPath = '/org/freedesktop/DBus';
    const [owner] = await call(bus, busPath, bus, 'GetNameOwner',
        new GLib.Variant('(s)', ['org.gnome.Shell']), '(s)');
    if (owner !== ownName)
        throw new Error('GNOME Shell no longer owns its bus name');
    const [uid] = await call(bus, busPath, bus, 'GetConnectionUnixUser',
        new GLib.Variant('(s)', [sender]), '(u)');
    const [pid] = await call(bus, busPath, bus, 'GetConnectionUnixProcessID',
        new GLib.Variant('(s)', [sender]), '(u)');
    const [unit] = await call(
        'org.freedesktop.systemd1', '/org/freedesktop/systemd1',
        'org.freedesktop.systemd1.Manager', 'GetUnit',
        new GLib.Variant('(s)', ['apple-watch-unlock.service']), '(o)');
    const [mainPid] = await call(
        'org.freedesktop.systemd1', unit, 'org.freedesktop.DBus.Properties', 'Get',
        new GLib.Variant('(ss)', ['org.freedesktop.systemd1.Service', 'MainPID']), '(v)');
    const [state] = await call(
        'org.freedesktop.systemd1', unit, 'org.freedesktop.DBus.Properties', 'Get',
        new GLib.Variant('(ss)', ['org.freedesktop.systemd1.Unit', 'ActiveState']), '(v)');
    const [currentPid] = await call(bus, busPath, bus, 'GetConnectionUnixProcessID',
        new GLib.Variant('(s)', [sender]), '(u)');
    if (uid !== expectedUid || pid === 0 || mainPid.deepUnpack() !== pid ||
        currentPid !== pid || state.deepUnpack() !== 'active')
        throw new Error('Unlock request is not from the active Watch service');
}
