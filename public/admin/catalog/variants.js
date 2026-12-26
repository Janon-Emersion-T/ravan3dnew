'use strict';

(() => {
    const section = document.getElementById('variant-section');
    const form = document.getElementById('variant-form');
    const parentName = document.getElementById('variant-product');
    const results = document.getElementById('variant-list');
    const status = document.getElementById('variant-status');
    const submit = form.querySelector('button[type=submit]');
    let productId;
    let variantId;
    let loadRequest;

    async function api(path, options) {
        const response = await fetch('/api/admin/catalog/products/' + path, options);
        if (!response.ok) {
            const error = await response.json().catch(() => ({}));
            throw new Error(error.error ?? 'Variant request failed.');
        }
        if (response.status !== 204) return response.json();
    }

    function edit(variant) {
        variantId = variant.id;
        for (const input of form.elements) {
            if (!input.name) continue;
            if (input.type === 'checkbox') input.checked = variant[input.name];
            else input.value = variant[input.name] ?? '';
        }
        form.elements.name.focus();
    }

    async function load() {
        loadRequest?.abort();
        const request = new AbortController();
        loadRequest = request;
        const rows = await api(productId + '/variants', { cache: 'no-store', signal: request.signal });
        if (loadRequest !== request || section.hidden) return;
        results.replaceChildren();
        for (const variant of rows) {
            const row = document.createElement('li');
            const button = document.createElement('button');
            button.type = 'button';
            button.textContent = 'Edit ' + variant.name;
            button.onclick = () => edit(variant);
            row.append(variant.sku + (variant.active ? ' · Active ' : ' · Inactive '), button);
            results.append(row);
        }
        if (!rows.length) {
            const empty = document.createElement('li');
            empty.textContent = 'No variants yet.';
            results.append(empty);
        }
    }

    document.addEventListener('catalog:product-edit', async ({ detail }) => {
        loadRequest?.abort();
        section.hidden = !detail;
        if (!detail) return;
        form.reset();
        productId = detail.id;
        parentName.textContent = detail.name;
        status.textContent = 'Loading variants…';
        results.replaceChildren();
        const selected = productId;
        try {
            await load();
            if (productId === selected) status.textContent = '';
        } catch (error) {
            if (error.name !== 'AbortError' && productId === selected) status.textContent = error.message;
        }
    });

    form.addEventListener('reset', () => { variantId = undefined; });
    form.addEventListener('submit', async event => {
        event.preventDefault();
        const selected = productId;
        const id = variantId ?? crypto.randomUUID();
        variantId = id;
        const values = {};
        for (const input of form.elements) {
            if (!input.name) continue;
            if (input.type === 'checkbox') values[input.name] = input.checked;
            else if (input.name === 'made_to_order') {
                values[input.name] = input.value === '' ? null : input.value === 'true';
            } else if (input.type === 'number') {
                values[input.name] = input.value === '' ? null : Number(input.value);
            } else values[input.name] = input.value;
        }
        submit.disabled = true;
        try {
            await api(selected + '/variants/' + id, {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify(values),
            });
            if (productId !== selected || section.hidden) return;
            form.reset();
            await load();
            if (productId === selected) status.textContent = 'Variant saved.';
        } catch (error) {
            if (error.name !== 'AbortError' && productId === selected) status.textContent = error.message;
        } finally {
            submit.disabled = false;
        }
    });
})();
