import { stages as manufacturingStages } from '/manufacturing/stages.js';

'use strict';

(() => {
    const orderPane = document.getElementById('orders');
    const checkout = document.getElementById('checkout');
    const status = document.getElementById('message');
    const params = new URLSearchParams(location.search);
    const format = new Intl.NumberFormat('en-CA', { style: 'currency', currency: 'CAD' });
    const money = cents => format.format(cents / 100);
    const describe = {
        awaiting_payment: 'Awaiting payment',
        paid: 'Paid',
        fulfilled: 'Collected',
        cancelled: 'Cancelled',
        expired: 'Expired',
    };
    async function showRefundRequests(order) {
        const endpoint = '/api/orders/' + order.id + '/refund-requests';
        const entries = await request(endpoint);
        if (!entries) return;
        const panel = element('section');
        panel.append(element('h3','Refund requests'));
        for (const entry of entries) {
            const decision = entry.decided_at
                ? (entry.approved_cents ? 'Approved ' + money(entry.approved_cents) : 'Declined')
                : 'Awaiting review';
            panel.append(element('p',money(entry.requested_cents) + ' ? ' + decision +
                (entry.refund_status ? ' ? ' + entry.refund_status.replaceAll('_',' ') : '')));
            panel.append(element('p',entry.reason));
            if (entry.note) panel.append(element('p',entry.note));
        }
        const remaining = order.total_cents - (order.refunds ?? [])
            .filter(row => !['failed','canceled'].includes(row.status))
            .reduce((sum,row) => sum + row.amount_cents,0);
        if (remaining > 0 && entries.length < 10 &&
            !entries.some(entry => !entry.decided_at || (entry.approved_cents && !entry.refund_status))) {
            const form = element('form');
            const amountLabel = element('label','Requested amount in CAD cents ');
            const amount = element('input');
            Object.assign(amount,{type:'number',required:true,min:1,max:remaining,step:1,value:remaining});
            amountLabel.append(amount);
            const reasonLabel = element('label','Reason ');
            const reason = element('textarea');
            Object.assign(reason,{required:true,maxLength:500});
            reasonLabel.append(reason);
            const submit = element('button','Request refund');
            form.append(amountLabel,reasonLabel,submit);
            let id = crypto.randomUUID();
            form.addEventListener('input', () => { id = crypto.randomUUID(); });
            form.addEventListener('submit',async event => {
                event.preventDefault();
                submit.disabled = true;
                try {
                    await request(endpoint,{id,amount_cents:Number(amount.value),reason:reason.value});
                    await viewOrder(order.id);
                } catch (error) {
                    status.textContent = error.message;
                    submit.disabled = false;
                }
            });
            panel.append(form);
        }
        orderPane.append(panel);
    }

    async function paymentEvidence(order) {
        const path = '/api/orders/' + order.id + '/payment-evidence';
        const entries = await request(path);
        if (!entries) return;
        const panel = element('section');
        panel.append(element('h3', 'Bank transfer evidence'));
        for (const entry of entries) {
            const row = element('p', entry.reference);
            if (entry.has_photograph) {
                const link = element('a', 'Download photograph');
                link.href = path + '/' + entry.id;
                row.append(' ? ', link);
            }
            panel.append(row);
        }
        if (order.status === 'awaiting_payment' && entries.length < 8) {
            const form = element('form');
            const label = element('label', 'Bank transfer reference ');
            const reference = element('input');
            Object.assign(reference, {required:true,maxLength:120});
            label.append(reference);
            const upload = element('label', 'Evidence photograph (optional) ');
            const file = element('input');
            Object.assign(file, {type:'file',accept:'image/jpeg,image/png'});
            upload.append(file);
            const button = element('button', 'Submit for verification');
            const feedback = element('p');
            feedback.setAttribute('role','status');
            form.append(label, upload, button, feedback);
            let id = crypto.randomUUID();
            form.addEventListener('input', () => { id = crypto.randomUUID(); });
            form.addEventListener('submit', async event => {
                event.preventDefault();
                button.disabled = true;
                try {
                    const selected = file.files[0];
                    if (selected && selected.size > 2 * 1024 * 1024) throw new Error('Select a photograph no larger than 2 MB.');
                    const photograph = selected ? await new Promise((resolve,reject) => {
                        const reader = new FileReader();
                        reader.onload = () => resolve(reader.result.split(',')[1]);
                        reader.onerror = () => reject(new Error('Could not read the photograph.'));
                        reader.readAsDataURL(selected);
                    }) : null;
                    await request(path, {id,reference:reference.value,photograph});
                    await viewOrder(order.id);
                } catch (error) {
                    feedback.textContent = error.message;
                    button.disabled = false;
                }
            });
            panel.append(form);
        }
        return panel;
    }

    let attempt;
    let deliveryAttempt;
    let cartRevision=0;

    function element(tag, value) {
        const node = document.createElement(tag);
        if (value !== undefined) node.textContent = value;
        return node;
    }

    async function request(endpoint, data, method='POST') {
        const options = { cache: 'no-store' };
        if (data !== undefined) {
            options.method = method;
            options.headers = { 'Content-Type': 'application/json' };
            options.body = JSON.stringify(data);
        }
        const response = await fetch(endpoint, options);
        if (response.status === 401) {
            const next = encodeURIComponent(location.pathname + location.search);
            location.assign('/login/?next=' + next);
            return null;
        }
        if (!response.ok) {
            const error = await response.json().catch(() => ({}));
            throw new Error(error.error ?? 'The order request failed.');
        }
        return response.status === 204 ? true : response.json();
    }

    function documentButton(order, label, kind, refundId) {
        const button = element('button', label);
        button.type = 'button';
        button.addEventListener('click', async () => {
            const endpoint = '/api/orders/' + order + '/documents';
            button.disabled = true;
            status.textContent = 'Preparing PDF…';
            try {
                const document = await request(endpoint, { kind, refund_id: refundId });
                if (document) location.assign(endpoint + '/' + document.id);
                status.textContent = '';
            } catch (error) {
                status.textContent = error.message;
            } finally {
                button.disabled = false;
            }
        });
        return button;
    }

    async function review() {
        const button = document.getElementById('review-checkout');
        const details = document.getElementById('checkout-details');
        button.disabled = true;
        details.replaceChildren(element('p', 'Loading collection options…'));
        try {
            const quote = await request('/api/checkout/collection');
            if (!quote) return;
            if (!attempt || attempt.offer_version !== quote.offer_version || attempt.revision !== quote.revision) {
                attempt = {
                    key: crypto.randomUUID(),
                    revision: quote.revision,
                    offer_version: quote.offer_version,
                    total_cents: quote.total_cents,
                };
            }
            const confirm = element('button', 'Place collection order');
            confirm.type = 'button';
            confirm.addEventListener('click', async () => {
                confirm.disabled = true;
                try {
                    const result = await request('/api/checkout/collection', attempt);
                    if (result) location.assign('/shop/?order=' + result.id);
                } catch (error) {
                    status.textContent = error.message;
                } finally {
                    confirm.disabled = false;
                }
            });
            details.replaceChildren(
                element('h2', 'Pay on collection'),
                element('p', quote.location),
                element('p', quote.instructions),
                element('p', 'Subtotal ' + money(quote.subtotal_cents)),
                ...(quote.promotion?[promotionLine(quote.promotion)]:[]),
                element('p', 'Tax ' + money(quote.tax_cents)),
                element('p', 'Pay on collection ' + money(quote.total_cents)),
                confirm,
            );
        } catch (error) {
            details.replaceChildren(element('p', error.message));
        } finally {
            button.disabled = false;
        }
    }

    async function reviewDelivery() {
        const details=document.getElementById('checkout-details');
        const button=document.getElementById('review-delivery');
        const revision=cartRevision;
        button.disabled=true;
        try {
            const addresses=await request('/api/account/addresses');
            if (!addresses || revision!==cartRevision) return;
            const manage=element('a','Manage your Canadian addresses');
            manage.href='/account/addresses/';
            details.replaceChildren(element('h2','Canadian delivery'),manage);
            if (!addresses.length) return;
            const form=element('form');
            const shipLabel=element('label','Shipping address ');
            const shipping=element('select');
            shipping.required=true;
            const billLabel=element('label','Billing address ');
            const billing=element('select');
            billing.add(new Option('Same as shipping',''));
            for (const address of addresses) {
                const summary=[address.label,address.line1,address.city,address.province,address.postal_code].join(', ');
                shipping.add(new Option(summary,address.id));
                billing.add(new Option(summary,address.id));
            }
            shipLabel.append(shipping);
            billLabel.append(billing);
            const calculate=element('button','Calculate delivery and tax');
            const result=element('div');
            form.append(shipLabel,billLabel,calculate);
            details.append(form,result);
            form.addEventListener('change',()=>result.replaceChildren());
            form.addEventListener('submit',async event=>{
                event.preventDefault();
                result.replaceChildren();
                calculate.disabled=true;
                const selection={shipping:shipping.value};
                if(billing.value)selection.billing=billing.value;
                try {
                    const reviewed=await request('/api/checkout/delivery/quote?'+new URLSearchParams(selection));
                    if(!reviewed || revision!==cartRevision || selection.shipping!==shipping.value
                       || (selection.billing ?? '')!==billing.value)return;
                    const q=reviewed.quote;
                    if(deliveryAttempt?.quote_version!==reviewed.quote_version){
                        deliveryAttempt={ ...selection,quote_version:reviewed.quote_version,key:crypto.randomUUID() };
                    }
                    const confirm=element('button','Place delivery order');
                    const order=deliveryAttempt;
                    confirm.addEventListener('click',async()=>{
                        confirm.disabled=true;
                        try{
                            const placed=await request('/api/checkout/delivery/quote',order);
                            if(placed)location.assign('/shop/?order='+placed.id);
                        }catch(error){status.textContent=error.message;}
                        finally{confirm.disabled=false;}
                    });
                    result.replaceChildren(element('p',q.zone_name+' · '+q.carrier),
                        element('p','Subtotal '+money(q.subtotal_cents)),
                        element('p','Delivery '+money(q.shipping_cents)),
                        ...(q.promotion?[promotionLine(q.promotion)]:[]),
                        ...q.taxes.map(t=>element('p',t.name+' '+money(t.amount_cents))),
                        element('p','Total '+money(q.total_cents)),
                        element('p','Payment instructions appear on your order.'),confirm);
                }catch(error){result.textContent=error.message;}
                finally{calculate.disabled=false;}
            });
        }catch(error){details.textContent=error.message;}
        finally{button.disabled=false;}
    }

    function setupOrders(title) {
        document.getElementById('shop-title').textContent = title;
        document.title = title + ' | Ravan3D';
        document.getElementById('browse-shop').hidden = false;
        orderPane.hidden = false;
        status.textContent = 'Loading orders…';
    }

    async function listOrders(page) {
        setupOrders('Your orders');
        orderPane.replaceChildren();
        try {
            const result = await request('/api/orders?page=' + page);
            if (!result) return;
            const orders = element('ul');
            for (const order of result.items) {
                const row = element('li');
                const date = new Date(order.created_at).toLocaleString();
                const link = element('a', date + ' · ' + money(order.total_cents));
                link.href = '/shop/?order=' + order.id;
                row.append(link, ' · ' + (order.status==='fulfilled'&&order.delivery_method==='shipping'?'Delivered':describe[order.status]));
                orders.append(row);
            }
            orderPane.append(orders);
            for (const [visible, label, target] of [
                [page > 1, 'Previous orders', page - 1], [result.has_more, 'Next orders', page + 1],
            ]) {
                if (!visible) continue;
                const button = element('button', label);
                button.addEventListener('click', () => listOrders(target));
                orderPane.append(button);
            }
            status.textContent = result.items.length ? '' : 'No orders on this page.';
        } catch (error) {
            status.textContent = error.message;
        }
    }

    async function viewOrder(id) {
        setupOrders('Order details');
        try {
            const order = await request('/api/orders/' + encodeURIComponent(id));
            if (!order) return;
            const lines = element('ul');
            for (const item of order.items) {
                const spec = item.specification;
                const label = [spec.name, spec.variant_name].filter(Boolean).join(' · ');
                lines.append(element('li', item.quantity + ' × ' + label + ' · ' + money(item.unit_cents) + ' each'));
            }
            orderPane.replaceChildren(
                element('h2', order.status === 'awaiting_payment' && order.payment_method === 'cash_on_collection'
                    ? 'Awaiting payment on collection' : order.status==='fulfilled'&&order.delivery_method==='shipping'
                        ? 'Delivered' : describe[order.status]),
                element('p', 'Order ' + order.id),
                ...(order.status==='awaiting_payment'&&order.payment_method==='bank_transfer'?[element('p','Pay by bank transfer')]:[]),
                lines,
                element('p', 'Subtotal ' + money(order.subtotal_cents)),
                element('p', 'Tax ' + money(order.tax_cents)),
                ...(order.delivery_method==='shipping'?[element('p','Delivery '+money(order.shipping_cents))]:[]),
                element('p', 'Total ' + money(order.total_cents)),
                element('p', order.location),
                element('p', order.instructions),
            );
            if(order.delivery){
                const address=order.delivery.shipping_address;
                orderPane.append(element('h3','Delivery address'),element('p',
                    [address.recipient,address.line1,address.line2,address.city,address.province,address.postal_code].filter(Boolean).join(', ')));
            }
            if(order.delivery_method==='studio_digital'){
                const downloads=element('a','Open licensed downloads');
                downloads.href='/studio/digital/';
                orderPane.append(downloads);
            }
            if(order.manufacturing_totals?.length){
                const totals=element('ul');
                for(const item of order.manufacturing_totals){
                    const label=['studio_model','catalog_customized','catalog_variant','catalog_product'].includes(item.item)
                        ?'Made-to-order item':item.item;
                    totals.append(element('li',label+' · '+item.ordered_quantity+' ordered · '+item.allocated_quantity
                        +' allocated · '+item.completed_quantity+' complete · '+item.delivered_quantity+' delivered'));
                }
                orderPane.append(element('h3','Manufacturing totals'),totals);
            }
            if(order.manufacturing?.length){
                const progress=element('ul');
                for(const item of order.manufacturing){
                    const estimate=item.estimated_completion
                        ?' ? Estimated completion '+new Date(item.estimated_completion).toLocaleDateString():'';
                    const label=['studio_model','catalog_customized','catalog_variant','catalog_product'].includes(item.item)
                        ?'Made-to-order item':item.item;
                    progress.append(element('li',item.quantity+' × '+label+' ? '+manufacturingStages[item.state]+estimate));
                }
                orderPane.append(element('h3','Manufacturing progress'),progress);
            }
            if(order.partner_shipments?.length){
                const shipments=element('ul');
                for(const shipment of order.partner_shipments){
                    const row=element('li',shipment.quantity+' item(s) ? '+shipment.carrier+' ? '+shipment.tracking_number
                        +' ? '+(shipment.delivered_at?'Delivered':'Dispatched'));
                    if(shipment.tracking_url){
                        const tracking=element('a','Track package');
                        tracking.href=shipment.tracking_url;
                        tracking.rel='noreferrer';
                        row.append(' ',tracking);
                    }
                    shipments.append(row);
                }
                orderPane.append(element('h3','Manufacturing shipments'),shipments);
            }
            if(order.shipment){
                orderPane.append(element('p',order.shipment.carrier+' · '+order.shipment.tracking_number));
                if(order.shipment.tracking_url){
                    const tracking=element('a','Track shipment');
                    tracking.href=order.shipment.tracking_url;
                    tracking.rel='noreferrer';
                    orderPane.append(tracking);
                }
            }
            if (order.status === 'awaiting_payment') {
                const stripe = order.payment_method === 'stripe';
                if (order.verified_manual_cents > 0) {
                    orderPane.append(element('p', 'Verified receipts ' + money(order.verified_manual_cents)),
                        element('p', 'Outstanding ' + money(order.total_cents - order.verified_manual_cents)));
                } else if (!stripe) {
                    orderPane.append(element('p', 'Hold ends ' + new Date(order.expires_at).toLocaleString()));
                }
                if (order.stripe_online) {
                    const pay = element('button', order.stripe_livemode
                        ? (stripe ? 'View Stripe checkout' : 'Pay with Stripe')
                        : (stripe ? 'View Stripe test checkout' : 'Pay with Stripe in test mode'));
                    pay.addEventListener('click', async () => {
                        pay.disabled = true;
                        try {
                            const result = await request('/api/orders/' + order.id + '/stripe', {});
                            if (result?.url) location.assign(result.url);
                            else if (result) await viewOrder(order.id);
                        } catch (error) {
                            status.textContent = error.message;
                            pay.disabled = false;
                        }
                    });
                    orderPane.append(pay);
                }
                if (stripe) {
                    const refresh = element('button', 'Refresh order status');
                    refresh.addEventListener('click', () => viewOrder(order.id));
                    orderPane.append(refresh);
                }
                const cancel = element('button', 'Cancel order');
                cancel.addEventListener('click', async () => {
                    if (!window.confirm('Cancel this order and release its reserved stock?')) return;
                    cancel.disabled = true;
                    try {
                        if (await request('/api/orders/' + order.id + (stripe ? '/stripe/cancel' : '/cancel'), {})) await viewOrder(order.id);
                    } catch (error) {
                        status.textContent = error.message;
                        cancel.disabled = false;
                    }
                });
                if (!order.verified_manual_cents) orderPane.append(cancel);
            }
            if (order.payment_method === 'bank_transfer') {
                const panel = await paymentEvidence(order);
                if (panel) orderPane.append(panel);
            }
            const paid = order.status === 'paid' || order.status === 'fulfilled';
            if (paid) {
                await showRefundRequests(order);
                orderPane.append(
                    element('h3', 'Payment documents'),
                    documentButton(order.id, 'Download invoice PDF', 'invoice'),
                    documentButton(order.id, 'Download receipt PDF', 'receipt'),
                );
            }
            if (order.refunds?.length) {
                const refunds = element('ul');
                for (const refund of order.refunds) {
                    const row = element('li', money(refund.amount_cents) + ' · ' + refund.status.replaceAll('_', ' '));
                    if (paid && refund.status === 'succeeded') {
                        row.append(' ',
                            documentButton(order.id, 'Download refund PDF', 'refund_confirmation', refund.id),
                            documentButton(order.id, 'Download credit note PDF', 'credit_note', refund.id),
                        );
                    }
                    refunds.append(row);
                }
                orderPane.append(element('h3','Refunds'),refunds);
            }
            status.textContent = '';
        } catch (error) {
            status.textContent = error.message;
        }
    }

    if (params.has('order')) viewOrder(params.get('order'));
    else if (params.has('orders')) listOrders(1);
    const promotionForm=document.getElementById('promotion-form');
    const promotionStatus=document.getElementById('promotion-status');

    function promotionLine(rule){
        if(rule.free_shipping)return element('p',rule.code+' · Free delivery');
        if(rule.credits)return element('p',rule.code+' · '+rule.credits+' Studio credits after payment');
        return element('p',rule.code+' · '+money(rule.discount_cents)+' off');
    }

    async function updatePromotion(code){
        try{
            if(!await request('/api/cart/promotion',{code},'PUT'))return;
            const saved=await request('/api/cart/promotion');
            promotionForm.elements.code.value=saved?.code??'';
            promotionStatus.textContent=saved?.code?'Review checkout to see eligible discounts.':'Promotion codes removed.';
            cartRevision++;
            attempt=undefined;
            deliveryAttempt=undefined;
            document.getElementById('checkout-details').replaceChildren();
        }catch(error){promotionStatus.textContent=error.message;}
    }

    promotionForm.addEventListener('submit',event=>{
        event.preventDefault();
        const code=promotionForm.elements.code.value.trim();
        if(code)updatePromotion(code);
    });
    document.getElementById('remove-promotion').addEventListener('click',()=>updatePromotion(null));
    document.getElementById('review-checkout').addEventListener('click', review);
    document.getElementById('review-delivery').addEventListener('click',reviewDelivery);
    document.addEventListener('cart:rendered', async ({ detail }) => {
        const revision=++cartRevision;
        const deliveryButton=document.getElementById('review-delivery');
        checkout.hidden = !detail.length || detail.some(item => !item.available);
        deliveryButton.hidden=true;
        document.getElementById('checkout-details').replaceChildren();
        attempt = undefined;
        deliveryAttempt=undefined;
        if (!checkout.hidden) {
            try {
                const availability=await request('/api/checkout/delivery');
                if(revision===cartRevision)deliveryButton.hidden=!availability?.enabled;
                const saved=await request('/api/cart/promotion');
                if(revision===cartRevision&&saved){
                    promotionForm.elements.code.value=saved.code??'';
                }
            }catch(error){status.textContent=error.message;}
        }
    });
})();
