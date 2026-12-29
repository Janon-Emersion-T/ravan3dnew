'use strict';

(() => {
    const section = document.getElementById('stock-exceptions');
    const form = document.getElementById('stock-exception-form');
    const list = document.getElementById('stock-exception-history');
    const status = document.getElementById('stock-exception-status');
    let product;
    let key = crypto.randomUUID();

    async function api(id, suffix, body) {
        const response = await fetch('/api/admin/catalog/products/' + id + '/' + suffix, body ? {
            method:'POST', headers:{'Content-Type':'application/json'}, body:JSON.stringify(body),
        } : {cache:'no-store'});
        if (!response.ok) {
            const error = await response.json().catch(() => ({}));
            throw new Error(error.error ?? 'Stock request failed.');
        }
        return response.status === 204 ? null : response.json();
    }

    async function history(id) {
        const entries = await api(id,'stock-exceptions');
        if (product !== id) return;
        list.replaceChildren(...entries.map(entry => {
            const row = document.createElement('li');
            row.textContent = [entry.variant ?? 'Base product',entry.kind.replaceAll('_',' '),
                'Quantity ' + entry.quantity,'Stock ' + entry.before_stock + ' ? ' + entry.after_stock,
                entry.reason,new Date(entry.recorded_at).toLocaleString()].join(' ? ');
            return row;
        }));
    }

    document.addEventListener('catalog:product-edit',async ({detail}) => {
        section.hidden = true;
        product = detail?.id;
        if (!product) return;
        const id = product;
        form.reset();
        key = crypto.randomUUID();
        status.textContent = '';
        try {
            const variants = await api(id,'variants');
            await history(id);
            if (product !== id) return;
            form.elements.variant_id.replaceChildren(new Option('Base product',''),
                ...variants.map(variant => new Option(variant.name,variant.id)));
            section.hidden = false;
        } catch (error) {
            if (product === id) status.textContent = error.message;
        }
    });

    form.addEventListener('input', () => { key = crypto.randomUUID(); });
    form.addEventListener('submit',async event => {
        event.preventDefault();
        const id = product;
        const values = Object.fromEntries(new FormData(form));
        const button = form.querySelector('button');
        button.disabled = true;
        try {
            await api(id,'stock-exceptions',{...values,id:key,quantity:Number(values.quantity),
                variant_id:values.variant_id || null,order_line_id:values.order_line_id || null});
            await history(id);
            if (product === id) {
                status.textContent = 'Movement recorded. Reload the catalog before editing the stock field.';
                key = crypto.randomUUID();
            }
        } catch (error) {
            status.textContent = error.message;
        } finally {
            button.disabled = false;
        }
    });
})();
