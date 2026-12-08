export const session = {name: 'session-bus'};
export const DBus = {session};
export const BusNameOwnerFlags = {NONE: 0};
export let owned = 0, unowned = 0;
export const bus_own_name_on_connection = () => ++owned;
export const bus_unown_name = () => { unowned++; };
export const signals = []; let exported = null, unexported = 0;
export const DBusExportedObject = { wrapJSObject(xml, obj) {
    exported = {xml, obj, export() { exported.path = '/org/wallora/Shell'; }, unexport() { unexported++; exported = null; },
        emit_signal(name, variant) { if (!exported) throw new Error('emit_signal while not exported'); signals.push({name, json: JSON.parse(variant.value[0])}); }};
    return exported;
}};
export const state = () => ({exported, unexported, xml: exported?.xml});
export const taken = () => signals.splice(0);
export default {session, DBus, BusNameOwnerFlags, bus_own_name_on_connection, bus_unown_name, DBusExportedObject};
