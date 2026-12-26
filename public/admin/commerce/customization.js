'use strict';

(() => {
    const container = document.getElementById('customization-queue');
    const status = document.getElementById('customization-queue-status');
    const format = new Intl.NumberFormat('en-CA', { style: 'currency', currency: 'CAD' });
    const endpoint = '/api/admin/customization/requests';
    function element(type, text) {
        const item = document.createElement(type);
        if (text !== undefined) item.textContent = text;
        return item;
    }
    async function load(page) {
        try {
            const response = await fetch(endpoint + '?page=' + page, { cache: 'no-store' });
            if (!response.ok) throw new Error('Customization requests require review permission.');
            const data = await response.json();
            container.replaceChildren();
            for (const request of data.items) {
                const spec = request.snapshot;
                const item = element('article');
                item.append(element('h3', spec.product + ' · ' + spec.sku),
                    element('p', 'Request ' + request.id),
                    element('p', spec.quantity + ' × ' + spec.dimensions_mm.join(' × ') + ' mm · ' + spec.material + ' · ' + spec.color),
                    element('p', '~' + spec.estimated_weight_g + ' g each · ' + format.format(spec.estimated_subtotal_cents / 100) + ' estimated subtotal'));
                if (spec.target_weight_g) item.append(element('p', 'Target weight ' + spec.target_weight_g + ' g'));
                if (spec.instructions) item.append(element('p', spec.instructions));
                const reissue=request.status==='quoted' && !request.order_id
                    && (!request.quote_expires_at || new Date(request.quote_expires_at)<=new Date());
                if (request.status === 'requested' || reissue) item.append(reviewForm(request, page));
                else item.append(element('p', (request.status === 'quoted'
                    ? 'Quoted ' + format.format(request.quoted_cents / 100) : 'Declined') + ' · ' + request.review_note));
                container.append(item);
            }
            for (const [visible, label, index] of [
                [page > 1, 'Previous requests', page - 1], [data.has_more, 'Next requests', page + 1],
            ]) {
                if (!visible) continue;
                const button = element('button', label);
                button.onclick = () => load(index);
                container.append(button);
            }
            status.textContent = data.items.length ? '' : 'No customization requests.';
        } catch (error) {
            status.textContent = error.message;
        }
    }
    function reviewForm(request, page) {
        const form = element('form');
        const noteLabel = element('label', 'Review note');
        const note = element('textarea');
        note.required = true;
        note.maxLength = 2000;
        noteLabel.append(note);
        const priceLabel = element('label', 'Quote total (CAD)');
        const price = element('input');
        price.type = 'number';
        price.min = '0';
        price.max = '1000000';
        price.step = '0.01';
        priceLabel.append(price);
        const quote = element('button', 'Send quote');
        quote.type = 'submit';
        quote.value = 'quote';
        const decline = element('button', 'Decline');
        decline.type = 'submit';
        decline.value = 'decline';
        const expiryLabel=element('label','Quote validity (days)');
        const expiry=element('input');
        Object.assign(expiry,{type:'number',min:'1',max:'90',step:'1',value:'14',required:true});
        expiryLabel.append(expiry);
        form.append(noteLabel, priceLabel, expiryLabel, quote, decline);
        form.addEventListener('submit', async event => {
            event.preventDefault();
            const quoted = event.submitter === quote;
            if (quoted && price.value === '') {
                price.focus();
                status.textContent = 'Enter a quote amount.';
                return;
            }
            quote.disabled = true;
            decline.disabled = true;
            try {
                const response = await fetch(endpoint + '/' + request.user_id + '/' + request.id, {
                    method: 'POST', headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify({ note: note.value, validity_days:Number(expiry.value),
                        quoted_cents: quoted ? Math.round(Number(price.value) * 100) : null }),
                });
                if (!response.ok) {
                    const data = await response.json().catch(() => ({}));
                    throw new Error(data.error ?? 'Review could not be saved.');
                }
                await load(page);
            } catch (error) {
                status.textContent = error.message;
            } finally {
                quote.disabled = false;
                decline.disabled = false;
            }
        });
        return form;
    }
    load(1);
})();
