'use strict';

(() => {
    const section = document.getElementById('stock-exceptions');
    const form = document.getElementById('stock-exception-form');
    const list = document.getElementById('stock-exception-history');
    const status = document.getElementById('stock-exception-status');
    const reportList = document.getElementById('finished-stock-report');
    const thresholdForm = document.getElementById('finished-stock-threshold');
    const locationCreate = document.getElementById('finished-stock-location-create');
    const locationForm = document.getElementById('finished-stock-location-assignment');
    const locationQuantity = document.getElementById('finished-stock-location-quantity');
    let locationData;
    let expectedQuantity = 0;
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
        await loadLocations(id);
        if (product !== id) return;
        reportList.replaceChildren(...rows.map(row => {
            const item = document.createElement('li');
            item.textContent = [row.name,'Available '+row.available,'Reserved '+row.reserved,
                'Sold '+row.sold,'Returned '+row.returned,'Damaged '+row.damaged,
                row.low_stock ? 'Low stock' : null].filter(Boolean).join(' ? ');
            return item;
        }));
    }

    function locationBalance() {
        const {variant_id,location_id,quantity} = locationForm.elements;
        const matchesItem = row => (row.variant_id ?? '') === variant_id.value;
        const balance = locationData.balances.find(row => matchesItem(row) && row.location_id === location_id.value);
        const reserved = locationData.reserved.find(row => matchesItem(row) && row.location_id === location_id.value);
        const total = summary.find(matchesItem)?.available ?? 0;
        const assigned = locationData.balances.filter(matchesItem).reduce((sum,row) => sum+row.quantity,0);
        expectedQuantity = balance?.quantity ?? 0;
        quantity.value = expectedQuantity;
        locationQuantity.textContent = (total-assigned) + ' unassigned units. ' +
            (reserved?.quantity ?? 0) + ' units held for unpaid orders at this location.';
    }

    async function loadLocations(id) {
        const data = await api(id,'stock-locations');
        if (id !== product) return;
        locationData = data;
        const {variant_id,location_id} = locationForm.elements;
        const currentVariant = variant_id.value;
        const currentLocation = location_id.value;
        variant_id.replaceChildren(...summary.map(row => new Option(row.name,row.variant_id ?? '')));
        location_id.replaceChildren(...data.locations.map(row => new Option(row.name,row.id)));
        if (summary.some(row => (row.variant_id ?? '') === currentVariant)) variant_id.value = currentVariant;
        if (data.locations.some(row => row.id === currentLocation)) location_id.value = currentLocation;
        locationForm.hidden = !summary.length || !data.locations.length;
        if (!locationForm.hidden) locationBalance();
    }

    locationForm.elements.variant_id.addEventListener('change',locationBalance);
    locationForm.elements.location_id.addEventListener('change',locationBalance);
    locationCreate.addEventListener('submit',async event => {
        event.preventDefault();
        const id = product;
        const button = event.submitter;
        button.disabled = true;
        try {
            const response = await fetch('/api/admin/catalog/stock-locations',{
                method:'POST',headers:{'Content-Type':'application/json'},
                body:JSON.stringify({id:crypto.randomUUID(),name:locationCreate.elements.name.value})
            });
            if (!response.ok) throw new Error((await response.json()).error ?? 'Could not create location.');
            if (id === product) locationCreate.reset();
            await loadLocations(id);
        } catch (error) {
            if (id === product) status.textContent = error.message;
        } finally {
            button.disabled = false;
        }
    });
    locationForm.addEventListener('submit',async event => {
        event.preventDefault();
        const id = product;
        const button = event.submitter;
        const values = Object.fromEntries(new FormData(locationForm));
        button.disabled = true;
        try {
            await api(id,'stock-locations',{...values,variant_id:values.variant_id || null,
                quantity:Number(values.quantity),expected_quantity:expectedQuantity});
            await report(id);
            if (id === product) status.textContent = 'Location quantity saved.';
        } catch (error) {
            if (id === product) status.textContent = error.message;
        } finally {
            button.disabled = false;
        }
    });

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
