'use strict';

(() => {
    const box = document.getElementById('customization-rules');
    const form = document.getElementById('customization-rule-form');
    const status = document.getElementById('customization-rule-status');
    const title = document.getElementById('customization-rule-product');
    const defaults = { min_scale_percent: 75, max_scale_percent: 150, base_print_minutes: 60,
        surcharge_cents: 0, max_quantity: 10, enabled: false, independent_scaling: false, studio_enabled: false };
    let product;
    async function api(id, body) {
        const options = { cache: 'no-store' };
        if (body) Object.assign(options, {
            method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
        });
        const result = await fetch('/api/admin/catalog/customization/' + id, options);
        if (!result.ok) throw new Error('Customization rules request failed.');
        if (result.status !== 204) return result.json();
    }
    document.addEventListener('catalog:product-edit', async ({ detail }) => {
        product = detail?.id;
        box.hidden = !detail;
        if (!detail) return;
        title.textContent = detail.name;
        status.textContent = 'Loading rules…';
        form.hidden = true;
        try {
            const values = await api(detail.id) ?? defaults;
            if (product !== detail.id) return;
            for (const input of form.elements) {
                if (!input.name) continue;
                if (input.type === 'checkbox') input.checked = values[input.name];
                else input.value = values[input.name];
            }
            status.textContent = '';
            form.hidden = false;
        } catch (error) {
            if (product === detail.id) status.textContent = error.message;
        }
    });
    form.addEventListener('submit', async event => {
        event.preventDefault();
        const id = product;
        const values = {};
        for (const input of form.elements) {
            if (!input.name) continue;
            values[input.name] = input.type === 'checkbox' ? input.checked : Number(input.value);
        }
        const button = form.querySelector('button');
        button.disabled = true;
        try {
            await api(id, values);
            if (product === id) status.textContent = 'Customization rules saved.';
        } catch (error) {
            if (product === id) status.textContent = error.message;
        } finally {
            button.disabled = false;
        }
    });
})();
