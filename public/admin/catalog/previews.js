'use strict';

(() => {
    const panel = document.getElementById('preview-editor');
    const title = document.getElementById('preview-product');
    const form = document.getElementById('preview-upload');
    const file = document.getElementById('preview-file');
    const remove = document.getElementById('preview-remove');
    const status = document.getElementById('preview-status');
    const submit = form.querySelector('button');
    let product;
    let loading;

    async function api(method, id, body, signal) {
        const options = { method, body, signal, cache: 'no-store' };
        if (body) options.headers = { 'Content-Type': 'model/gltf-binary' };
        const response = await fetch('/api/admin/catalog/previews/' + id, options);
        if (!response.ok) {
            const issue = await response.json().catch(() => ({}));
            throw new Error(issue.error ?? 'Preview request failed.');
        }
        if (response.status !== 204) return response.json();
    }

    document.addEventListener('catalog:product-edit', async ({ detail }) => {
        loading?.abort();
        panel.hidden = !detail;
        product = detail?.id;
        if (!detail) return;
        const controller = new AbortController();
        loading = controller;
        title.textContent = detail.name;
        status.textContent = 'Checking for a preview…';
        remove.hidden = true;
        form.reset();
        try {
            const result = await api('GET', product, undefined, controller.signal);
            if (loading !== controller) return;
            remove.hidden = !result.present;
            status.textContent = result.present ? 'Public preview uploaded.' : 'No preview uploaded.';
        } catch (error) {
            if (error.name !== 'AbortError' && loading === controller) status.textContent = error.message;
        }
    });

    async function save(method) {
        const id = product;
        const selected = file.files[0];
        if (method === 'PUT' && (!selected || selected.size > 12 * 1024 * 1024)) {
            status.textContent = 'Select a GLB up to 12 MiB.';
            return;
        }
        submit.disabled = true;
        remove.disabled = true;
        try {
            await api(method, id, method === 'PUT' ? selected : undefined);
            if (id !== product) return;
            form.reset();
            remove.hidden = method !== 'PUT';
            status.textContent = method === 'PUT' ? 'Public preview uploaded.' : 'Public preview removed.';
        } catch (error) {
            if (id === product) status.textContent = error.message;
        } finally {
            submit.disabled = false;
            remove.disabled = false;
        }
    }

    form.addEventListener('submit', event => { event.preventDefault(); save('PUT'); });
    remove.addEventListener('click', () => {
        if (window.confirm('Remove the public product preview?')) save('DELETE');
    });
})();
