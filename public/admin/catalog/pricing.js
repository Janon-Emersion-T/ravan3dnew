'use strict';
{
    const section = document.getElementById('retail-policy');
    const target = document.getElementById('retail-target');
    const settings = document.getElementById('retail-settings');
    const status = document.getElementById('retail-status');
    let base, url, revision;

    async function request(path, data) {
        const response = await fetch(path, data ? {
            method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(data)
        } : { cache: 'no-store' });
        const result = await response.json();
        if (!response.ok) throw Error(result.error ?? 'Pricing request failed');
        return result;
    }
    function display(result) {
        revision = result.revision;
        status.textContent = revision ? `Price CAD cents ${result.retail_cents} · Minimum ${result.floor_cents}`
            : 'Fixed catalog price';
    }
    document.addEventListener('catalog:product-edit', async event => {
        section.hidden = settings.hidden = true;
        if (!event.detail) return;
        const path = '/api/admin/catalog/products/' + event.detail.id;
        base = path;
        try {
            const variants = await request(path + '/variants');
            if (path !== base) return;
            target.elements.variant.replaceChildren(new Option('Product', ''),
                ...variants.map(v => new Option(v.name, v.id)));
            section.hidden = false;
            status.textContent = '';
        } catch (error) { status.textContent = error.message; }
    });
    target.elements.variant.onchange = () => { settings.hidden = true; };
    target.onsubmit = async event => {
        event.preventDefault();
        settings.hidden = true;
        const variant = target.elements.variant.value;
        url = base + '/pricing' + (variant ? '?variant=' + variant : '');
        try {
            const result = await request(url);
            settings.reset();
            display(result);
            for (const [key, value] of Object.entries({ ...result.settings, ...result.settings?.policy })) {
                const field = settings.elements[key];
                if (!field) continue;
                if (field.type === 'checkbox') field.checked = value;
                else field.value = value ?? '';
            }
            settings.hidden = false;
        } catch (error) { status.textContent = error.message; }
    };
    settings.onsubmit = async event => {
        event.preventDefault();
        const policy = {};
        const fields = settings.elements;
        for (const field of fields) {
            if (!field.name || ['base_cents', 'override_cents', 'reason'].includes(field.name)) continue;
            policy[field.name] = field.type === 'number' ? Number(field.value)
                : field.type === 'checkbox' ? field.checked : field.value;
        }
        const data = { revision, policy, base_cents: Number(fields.base_cents.value),
            override_cents: fields.override_cents.value === '' ? null : Number(fields.override_cents.value),
            reason: fields.reason.value };
        try { display(await request(url, data)); }
        catch (error) { status.textContent = error.message; }
    };
}
