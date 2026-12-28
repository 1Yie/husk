// This prelude and the user body both run inside the isolated VM. Only the
// host bridge grants capabilities. Nothing returned by this code is trusted.
const bridge = globalThis.tools;
const ALL_TOOLS = [];
let cursor = null;
do {
    const page = await bridge.list({ cursor });
    ALL_TOOLS.push(...page.tools);
    cursor = page.next_cursor;
} while (cursor != null);

const normalize = name => name.toLowerCase().replace(/[^a-z0-9]/g, "");
const methods = Object.create(null);
const aliases = new Map();
for (const { name } of ALL_TOOLS) {
    const alias = normalize(name);
    aliases.set(alias, aliases.has(alias) ? undefined : name);
    const method = args => bridge.call(name, args ?? {});
    methods[name] = method;
    const identifier = name.replace(/[^a-zA-Z0-9_$]/g, "_");
    methods[identifier] ??= method;
}
const tools = new Proxy(methods, {
    get(target, name) {
        if (typeof name === "string") return target[name] ?? target[aliases.get(normalize(name))];
    }
});
const searchTools = async (query, { limit = 8, namespace } = {}) => {
    const words = String(query).toLowerCase().split(/\s+/);
    return ALL_TOOLS.filter(t => !namespace || t.name.startsWith(namespace + "__"))
        .map(t => ({ t, score: words.reduce((n, word) => n +
            (t.name.toLowerCase().includes(word) ? 4 : t.description.toLowerCase().includes(word) ? 1 : 0), 0) }))
        .filter(hit => hit.score).sort((a, b) => b.score - a.score).slice(0, limit).map(hit => hit.t);
};
const describeTool = async name => {
    const actual = ALL_TOOLS.find(t => t.name === name)?.name ?? aliases.get(normalize(name));
    if (actual) return bridge.describe(actual);
};
const api = async (...queries) => {
    const result = [];
    for (const query of queries) {
        const tool = typeof query === "string" && await describeTool(query);
        if (tool) result.push(tool);
        else result.push(...await searchTools(query.query ?? (typeof query === "string" ? query : ""), query));
    }
    return result;
};

const values = new Map(Object.entries(initialValues));
let changed = false;
const store = (key, value) => {
    if (typeof key !== "string") throw TypeError("store requires a string key");
    if (value === undefined) values.delete(key);
    else values.set(key, JSON.parse(JSON.stringify(value)));
    changed = true;
};
const load = key => values.has(key) ? JSON.parse(JSON.stringify(values.get(key))) : undefined;
const output = [];
const images = [];
const text = value => { output.push(typeof value === "string" ? value : (JSON.stringify(value) ?? "undefined")); };
const image = value => {
    const handles = value?.type === "images" ? value.images : [value];
    if (!Array.isArray(handles) || handles.some(h => h?.type !== "image" || !Number.isInteger(h.index)))
        throw TypeError("Expected a tool image or image group");
    for (const handle of handles) images.push(handle.index);
};
const stop = Symbol();
const exit = () => { throw stop; };
let error = null;
try {
    const result = await (async () => {
        /* USER_SCRIPT */
    })();
    if (result !== undefined) text(result);
} catch (e) {
    if (e !== stop) error = String(e);
}
return { output, images, error, values: changed && error === null ? Object.fromEntries(values) : null };
