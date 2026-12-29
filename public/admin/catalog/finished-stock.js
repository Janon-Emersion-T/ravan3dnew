'use strict';

(() => {
    const section = document.getElementById('stock-exceptions');
    const form = document.getElementById('stock-exception-form');
    const list = document.getElementById('stock-exception-history');
    const status = document.getElementById('stock-exception-status');
    const reportList = document.getElementById('finished-stock-report');
    const thresholdForm = document.getElementById('finished-stock-threshold');
    let summary = [];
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

    function thresholdValue() {
        const row = summary.find(item => (item.variant_id ?? '') === thresholdForm.elements.variant_id.value);
        thresholdForm.elements.threshold.value = row?.threshold ?? '';
    }

    async function report(id) {
        const rows = await api(id,'stock-report');
        if (product !== id) return;
        summary = rows;
        const previous = thresholdForm.elements.variant_id.value;
        thresholdForm.elements.variant_id.replaceChildren(...rows.map(row => new Option(row.name,row.variant_id ?? '')));
        if (rows.some(row => (row.variant_id ?? '') === previous)) thresholdForm.elements.variant_id.value = previous;
        thresholdValue();
        thresholdForm.hidden = !rows.length;
        reportList.replaceChildren(...rows.map(row => {
            const item = document.createElement('li');
            item.textContent = [row.name,'Available '+row.available,'Reserved '+row.reserved,
                'Sold '+row.sold,'Returned '+row.returned,'Damaged '+row.damaged,
                row.low_stock ? 'Low stock' : null].filter(Boolean).join(' ? ');
            return item;
        }));
    }

    thresholdForm.elements.variant_id.addEventListener('change',thresholdValue);
    thresholdForm.addEventListener('submit',async event => {
        event.preventDefault();
        const id = product;
        const button = thresholdForm.querySelector('button');
        button.disabled = true;
        try {
            const {variant_id,threshold} = thresholdForm.elements;
            await api(id,'stock-report',{variant_id:variant_id.value || null,
                threshold:threshold.value === '' ? null : Number(threshold.value)});
            await report(id);
            if (product === id) status.textContent = 'Stock threshold saved.';
        } catch (error) {
            if (product === id) status.textContent = error.message;
        } finally {
            button.disabled = false;
        }
    });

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
            await Promise.all([history(id),report(id)]);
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
            await Promise.all([history(id),report(id)]);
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
