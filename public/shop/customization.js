'use strict';

(() => {
    const panel = document.getElementById('customization');
    const requests = document.getElementById('customization-requests');
    const format = new Intl.NumberFormat('en-CA', { style: 'currency', currency: 'CAD' });
    const path = '/api/catalog/customization/';
    let active;

    function node(tag, text) {
        const element = document.createElement(tag);
        if (text !== undefined) element.textContent = text;
        return element;
    }

    async function api(endpoint, options = {}) {
        const response = await fetch(endpoint, { cache: 'no-store', ...options });
        if (response.status === 401) {
            location.assign('/login/?next=' + encodeURIComponent(location.pathname + location.search));
            return null;
        }
        if (!response.ok) {
            const result = await response.json().catch(() => ({}));
            throw new Error(result.error ?? 'Customization is unavailable.');
        }
        return response.status === 204 ? true : response.json();
    }

    function numberField(title, min, max, value, required = true) {
        const label = node('label', title);
        const input = node('input');
        input.type = 'number';
        input.min = min;
        input.max = max;
        input.step = '1';
        input.value = value;
        input.required = required;
        label.append(input);
        return { label, input };
    }

    function showForm(product, offer, rules) {
        const details = node('details');
        const title = node('summary', 'Customize this option');
        const form = node('form');
        const preview = node('p');
        preview.setAttribute('role', 'status');
        const scale = numberField('Scale (%)', rules.min_scale_percent, rules.max_scale_percent, 100);
        const quantity = numberField('Quantity', 1, rules.max_quantity, 1);
        const weight = numberField('Target weight (g, optional)', 1, 1000000, '', false);
        const instructions = node('textarea');
        instructions.maxLength = 2000;
        const note = node('label', 'Design changes or personalization (optional)');
        note.append(instructions);
        form.append(scale.label, quantity.label, weight.label, note);
        const mode = node('select');
        mode.add(new Option('Proportional scale', 'scale'));
        mode.add(new Option('Set individual dimensions', 'dimensions'));
        const dimensions = ['Height', 'Width', 'Depth'].map((label, index) => {
            const size = [offer.height_mm, offer.width_mm, offer.depth_mm][index];
            return numberField(label + ' (mm)', Math.ceil(size * rules.min_scale_percent / 100),
                Math.floor(size * rules.max_scale_percent / 100), size);
        });
        if (rules.independent_scaling) {
            const type = node('label', 'Dimensions');
            type.append(mode);
            form.prepend(type);
            for (const field of dimensions) {
                field.label.hidden = true;
                field.input.disabled = true;
                form.append(field.label);
            }
        }
        const submit = node('button', 'Request customization quote');
        submit.type = 'submit';
        form.append(submit);
        details.append(title, node('p', 'Estimates are based on the selected material and colour. Staff review the design and confirm the price.'), form, preview);
        panel.replaceChildren(details);
        panel.hidden = false;
        let timer;
        let pending;
        let key = crypto.randomUUID();

        function values() {
            return {
                variant_id: product.id === offer.id ? null : offer.id,
                scale_percent: mode.value === 'dimensions' ? 100 : Number(scale.input.value),
                dimensions_mm: mode.value === 'dimensions'
                    ? dimensions.map(field => Number(field.input.value)) : null,
                quantity: Number(quantity.input.value),
                target_weight_g: weight.input.value ? Number(weight.input.value) : null,
                instructions: instructions.value,
            };
        }

        function options(signal) {
            return {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify(values()),
                signal,
            };
        }

        function refresh() {
            pending?.abort();
            clearTimeout(timer);
            if (!details.open || !form.checkValidity()) return;
            timer = setTimeout(async () => {
                const current = new AbortController();
                pending = current;
                try {
                    const result = await api(path + product.id, options(current.signal));
                    if (!result || current !== pending) return;
                    document.dispatchEvent(new CustomEvent('catalog:customization-preview', { detail: result }));
                    const dimensions = result.dimensions_mm.join(' × ') + ' mm';
                    preview.textContent = dimensions + ' · about ' + result.estimated_weight_g + ' g and '
                        + result.estimated_print_minutes + ' print minutes each · '
                        + format.format(result.estimated_subtotal_cents / 100) + ' estimated subtotal';
                } catch (error) {
                    if (error.name !== 'AbortError' && current === pending) preview.textContent = error.message;
                }
            }, 250);
        }

        mode.addEventListener('change', () => {
            const individual = mode.value === 'dimensions';
            scale.label.hidden = individual;
            scale.input.disabled = individual;
            for (const field of dimensions) {
                field.label.hidden = !individual;
                field.input.disabled = !individual;
            }
        });
        details.addEventListener('toggle', () => {
            if (!details.open) document.dispatchEvent(new CustomEvent('catalog:customization-reset'));
            refresh();
        });
        form.addEventListener('input', () => { key = crypto.randomUUID(); refresh(); });
        form.addEventListener('change', refresh);
        form.addEventListener('submit', async event => {
            event.preventDefault();
            submit.disabled = true;
            try {
                if (await api(path + product.id + '/requests/' + key, options())) {
                    const link = node('a', 'View your requests');
                    link.href = '/shop/?requests=1';
                    preview.replaceChildren('Request submitted. ', link);
                }
            } catch (error) {
                preview.textContent = error.message;
                submit.disabled = false;
            }
        });

        return () => { pending?.abort(); clearTimeout(timer); };
    }

    let dispose;
    document.addEventListener('catalog:offer-selected', async ({ detail: { product, offer } }) => {
        active?.abort();
        dispose?.();
        panel.hidden = true;
        const request = new AbortController();
        active = request;
        try {
            const response = await fetch(path + product.id, { signal: request.signal });
            if (!response.ok) return;
            const rules = await response.json();
            if (active === request) dispose = showForm(product, offer, rules);
        } catch (error) {
            if (error.name !== 'AbortError' && active === request) {
                panel.hidden = false;
                panel.textContent = 'Customization could not load.';
            }
        }
    });

    async function list(page) {
        document.getElementById('shop-title').textContent = 'Customization requests';
        document.title = 'Customization requests | Ravan3D';
        document.getElementById('browse-shop').hidden = false;
        requests.hidden = false;
        const status = document.getElementById('message');
        status.textContent = 'Loading requests…';
        try {
            const data = await api('/api/customization/requests?page=' + page);
            if (!data) return;
            requests.replaceChildren();
            for (const item of data.items) {
                const entry = node('article');
                const spec = item.snapshot;
                const state = { requested: 'Awaiting review', quoted: 'Quote available', declined: 'Declined' };
                entry.append(node('h2', spec.product),
                    node('p', state[item.status] + ' · ' + spec.quantity + ' × ' + spec.dimensions_mm.join(' × ') + ' mm'));
                if (item.quoted_cents !== null) entry.append(node('p', format.format(item.quoted_cents / 100)));
                if (item.review_note) entry.append(node('p', item.review_note));
                if (item.order_id) {
                    const order=node('a','View order');
                    order.href='/shop/?order='+item.order_id;
                    entry.append(order);
                } else if (item.quote_expires_at && new Date(item.quote_expires_at)>new Date()) {
                    entry.append(node('p','Quote valid until '+new Date(item.quote_expires_at).toLocaleString()));
                    const delivery=node('a','Review delivery');
                    delivery.href='/shop/delivery/?customization='+encodeURIComponent(item.id);
                    entry.append(delivery);
                    const review=node('button','Review collection order');
                    const payment=node('div');
                    const codeLabel=node('label','Promotion codes, separated by commas (optional)');
                    const promoCode=node('input');
                    promoCode.maxLength=168;
                    promoCode.autocomplete='off';
                    promoCode.addEventListener('input',()=>payment.replaceChildren());
                    codeLabel.append(promoCode);
                    const endpoint='/api/customization/requests/'+item.id+'/collection';
                    review.addEventListener('click',async()=>{
                        review.disabled=true;
                        try{
                            const code=promoCode.value.trim();
                            const totals=await api(endpoint+(code?'?'+new URLSearchParams({promo_code:code}):''));
                            if(!totals||code!==promoCode.value.trim())return;
                            const place=node('button','Accept quote and place order');
                            place.addEventListener('click',async()=>{
                                place.disabled=true;
                                try{
                                    const order=await api(endpoint,{method:'POST',headers:{'Content-Type':'application/json'},
                                        body:JSON.stringify({revision:totals.revision,quote_version:totals.quote_version,total_cents:totals.total_cents,
                                            promo_code:code||null,promotion_version:totals.promotion_version})});
                                    if(order)location.assign('/shop/?order='+order.id);
                                }catch(error){status.textContent=error.message;}
                                finally{place.disabled=false;}
                            });
                            payment.replaceChildren(node('p',totals.location),node('p',totals.instructions),
                                ...(totals.promotion?[node('p',totals.promotion.code+(totals.promotion.discount_cents
                                    ?' ? '+format.format(totals.promotion.discount_cents/100)+' off':'')
                                    +(totals.promotion.credits?' ? '+totals.promotion.credits+' bonus credits':''))]:[]),
                                node('p','Tax '+format.format(totals.tax_cents/100)),
                                node('p','Total '+format.format(totals.total_cents/100)),place);
                        }catch(error){status.textContent=error.message;}
                        finally{review.disabled=false;}
                    });
                    entry.append(codeLabel,review,payment);
                } else if(item.status==='quoted'){
                    entry.append(node('p','This quote requires staff renewal.'));
                }
                requests.append(entry);
            }
            if (page > 1) {
                const previous = node('button', 'Previous requests');
                previous.onclick = () => list(page - 1);
                requests.append(previous);
            }
            if (data.has_more) {
                const next = node('button', 'Next requests');
                next.onclick = () => list(page + 1);
                requests.append(next);
            }
            status.textContent = data.items.length ? '' : 'No customization requests.';
        } catch (error) {
            status.textContent = error.message;
        }
    }

    if (new URLSearchParams(location.search).has('requests')) list(1);
})();
