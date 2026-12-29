'use strict';

const $ = id => document.getElementById(id);
const format = new Intl.NumberFormat('en-CA', { style: 'currency', currency: 'CAD' });
const money = cents => format.format(cents / 100);

function element(tag, value) {
    const node = document.createElement(tag);
    if (value !== undefined) node.textContent = value;
    return node;
}

async function api(path, body) {
    const options = { cache: 'no-store' };
    if (body !== undefined) {
        options.method = 'POST';
        options.headers = { 'Content-Type': 'application/json' };
        options.body = JSON.stringify(body);
    }
    const response = await fetch('/api/admin' + path, options);
    if (!response.ok) {
        const result = await response.json().catch(() => ({}));
        throw new Error(result.error ?? 'The request failed.');
    }
    return response.status === 204 ? true : response.json();
}

async function loadPolicy() {
    try {
        const policy = await api('/commerce/collection');
        const form = $('policy');
        form.elements.enabled.checked = policy.enabled;
        form.elements.location.value = policy.location;
        form.elements.instructions.value = policy.instructions;
        form.elements.hold_hours.value = policy.hold_hours;
        form.elements.tax_percent.value = policy.tax_basis_points / 100;
        form.hidden = false;
    } catch (error) {
        $('policy-status').textContent = error.message;
    }
}

$('policy').addEventListener('submit', async event => {
    event.preventDefault();
    const controls = event.currentTarget.elements;
    const submit = event.currentTarget.querySelector('button[type=submit]');
    submit.disabled = true;
    try {
        await api('/commerce/collection', {
            enabled: controls.enabled.checked,
            location: controls.location.value,
            instructions: controls.instructions.value,
            hold_hours: Number(controls.hold_hours.value),
            tax_basis_points: Math.round(Number(controls.tax_percent.value) * 100),
        });
        $('policy-status').textContent = 'Collection policy saved.';
    } catch (error) {
        $('policy-status').textContent = error.message;
    } finally {
        submit.disabled = false;
    }
});

const statuses = {
    awaiting_payment: 'Awaiting payment',
    paid: 'Paid',
    fulfilled: 'Collected',
    cancelled: 'Cancelled',
    expired: 'Expired',
};
let currentPage = 1;

async function showOrder(id) {
    try {
        const order = await api('/orders/' + id);
        const detail = $('admin-order');
        const items = element('ul');
        for (const item of order.items) {
            const spec = item.specification;
            const label = [spec.name, spec.variant_name, spec.sku].filter(Boolean).join(' · ');
            const fulfillment = item.origin==='studio_credits' ? spec.credits+' generation credits'
                : spec.made_to_order ? 'Make to order' : 'Reserved stock';
            const locations = (item.stock_locations ?? []).map(stock => stock.quantity + ' from ' + stock.name);
            const remaining = item.quantity - (item.stock_locations ?? []).reduce((total,stock) => total + stock.quantity,0);
            if (item.stock_locations && remaining > 0) locations.push(remaining + ' from unassigned stock');
            items.append(element('li', item.quantity + ' × ' + label + ' · ' + fulfillment + (locations.length ? ' ? ' + locations.join(', ') : '')));
        }
        const manufacturing=element('a','Manufacturing assignments');
        manufacturing.href='/admin/commerce/manufacturing/?order='+encodeURIComponent(order.id);
        detail.replaceChildren(
            element('h3', order.id),
            ...(order.status==='paid'?[manufacturing]:[]),
            element('p', statuses[order.status] + ' · ' + money(order.total_cents)),
            element('p', order.delivery_method==='shipping'?'Delivery '+money(order.shipping_cents):
                order.delivery_method==='studio_credits'?'Generation credit purchase':
                order.delivery_method==='studio_design'?'Professional design '+order.design_stage:
                order.delivery_method==='studio_digital'?'Digital model purchase':'Collection '+order.location),
            items,
        );
        showManualReceipts(order,detail);
        if (order.payment_method === 'bank_transfer' && order.can_verify_payment) {
            const path = '/orders/' + order.id + '/payment-evidence';
            const evidence = await api(path);
            if (evidence.length) {
                const panel = element('section');
                panel.append(element('h4','Customer-submitted bank transfer evidence'));
                for (const entry of evidence) {
                    const row = element('p',entry.reference);
                    if (entry.has_photograph) {
                        const link = element('a','Download photograph');
                        link.href = '/api/admin' + path + '/' + entry.id;
                        row.append(' ? ',link);
                    }
                    panel.append(row);
                }
                detail.append(panel);
            }
        }
        const actions = order.status === 'awaiting_payment'
            ? (order.payment_method === 'stripe' ? [] :
                (order.verified_manual_cents ? [] : [['cancel','Cancel order']]))
            : order.status === 'paid' && order.delivery_method==='collection' ? [['fulfill', 'Mark collected']] : [];
        for (const [value, label] of actions) {
            const button = element('button', label);
            button.addEventListener('click', async () => {
                if (!window.confirm(label + '?')) return;
                button.disabled = true;
                try {
                    await api('/orders/' + id, value);
                    await Promise.all([showOrder(id), loadOrders(currentPage)]);
                } catch (error) {
                    $('orders-status').textContent = error.message;
                    button.disabled = false;
                }
            });
            detail.append(button);
        }
        detail.hidden = false;
        if (order.delivery) showShipment(order,detail);
        if (order.payment_method === 'stripe' && order.can_reconcile) {
            await showStripe(id, detail);
            const disputes = await api('/orders/' + id + '/stripe/disputes');
            if (disputes.length) detail.append(element('h4','Stripe disputes'));
            for (const dispute of disputes) {
                detail.append(element('p',[dispute.dispute_id,money(dispute.amount_cents),
                    dispute.status.replaceAll('_',' '),dispute.reason,
                    dispute.evidence_due_at ? 'Evidence due ' + new Date(dispute.evidence_due_at).toLocaleString() : null]
                    .filter(Boolean).join(' ? ')));
            }
        }
        if (order.delivery?.stripe_tax_calculation && order.can_reconcile) await showStripeTax(id,detail);
        showRefunds(order, detail);
        if (order.can_refund) await showRefundRequests(order, detail);
    } catch (error) {
        $('orders-status').textContent = error.message;
    }
}

function showManualReceipts(order, detail) {
    if (!['cash_on_collection','bank_transfer'].includes(order.payment_method)) return;
    const pending = order.status === 'awaiting_payment';
    if (!pending && !order.manual_receipts?.length) return;
    const section = element('section');
    const endpoint = '/orders/' + order.id + '/manual-receipts';
    const balance = order.total_cents - order.verified_manual_cents;
    section.append(element('h4','Verified manual receipts'));
    if (pending) section.append(element('p', 'Outstanding ' + money(balance)));
    async function submit(button, path, payload) {
        button.disabled = true;
        try {
            await api(path, payload);
            await Promise.all([showOrder(order.id), loadOrders(currentPage)]);
        } catch (error) {
            $('orders-status').textContent = error.message;
            button.disabled = false;
        }
    }
    for (const receipt of order.manual_receipts ?? []) {
        section.append(element('p', money(receipt.amount_cents) + ' ? ' + receipt.reference +
            (receipt.reversed_at ? ' ? Reversed: ' + receipt.reason : '')));
        if (!pending || !order.can_verify_payment || receipt.reversed_at) continue;
        const button = element('button','Reverse receipt');
        button.addEventListener('click', () => {
            const reason = window.prompt('Reason for reversing the verified receipt');
            if (reason?.trim()) submit(button, endpoint + '/' + receipt.id + '/reverse', {reason});
        });
        section.append(button);
    }
    if (pending && order.can_verify_payment && balance > 0) {
        const form = element('form');
        const amount = element('input');
        Object.assign(amount, {type:'number',min:'1',max:String(balance),step:'1',required:true,value:String(balance)});
        const reference = element('input');
        Object.assign(reference, {required:true,maxLength:120});
        const amountLabel = element('label','Verified amount in CAD cents ');
        const referenceLabel = element('label','Payment reference ');
        amountLabel.append(amount);
        referenceLabel.append(reference);
        const button = element('button','Record verified receipt');
        form.append(amountLabel, referenceLabel, button);
        let id = crypto.randomUUID();
        form.addEventListener('input', () => { id = crypto.randomUUID(); });
        form.addEventListener('submit', event => {
            event.preventDefault();
            submit(button, endpoint, {id,amount_cents:Number(amount.value),reference:reference.value});
        });
        section.append(form);
    }
    detail.append(section);
}

async function loadOrders(page) {
    try {
        const orders = await api('/orders?page=' + page);
        currentPage = page;
        const container = $('order-list');
        container.replaceChildren();
        for (const order of orders.items) {
            const row = element('div');
            const button = element('button', 'View order ' + order.id);
            button.addEventListener('click', () => showOrder(order.id));
            row.append(button, ' ' + statuses[order.status] + ' · ' + money(order.total_cents));
            container.append(row);
        }
        for (const [visible, label, target] of [
            [page > 1, 'Previous orders', page - 1], [orders.has_more, 'Next orders', page + 1],
        ]) {
            if (!visible) continue;
            const button = element('button', label);
            button.addEventListener('click', () => loadOrders(target));
            container.append(button);
        }
        $('orders-status').textContent = orders.items.length ? '' : 'No orders on this page.';
    } catch (error) {
        $('orders-status').textContent = error.message;
    }
}

function showShipment(order,detail){
    const section=element('section');
    const to=order.delivery.shipping_address;
    section.append(element('h4','Shipping address'),element('p',
        [to.recipient,to.line1,to.line2,to.city,to.province,to.postal_code].filter(Boolean).join(', ')));
    if(to.notes)section.append(element('p',to.notes));
    if(order.shipment){
        section.append(element('p',order.shipment.status+' · '+order.shipment.carrier+' · '+order.shipment.tracking_number));
    }
    detail.append(section);
    if(order.status!=='paid')return;
    const form=element('form');
    for(const [key,label,value] of [
        ['carrier','Carrier',order.shipment?.carrier ?? order.delivery.carrier],
        ['tracking_number','Tracking number',order.shipment?.tracking_number],
        ['tracking_url','Tracking link (HTTPS)',order.shipment?.tracking_url]
    ]){
        const wrapper=element('label',label);
        const input=element('input');
        input.name=key;
        input.type=key==='tracking_url'?'url':'text';
        input.required=key!=='tracking_url';
        input.value=value ?? '';
        wrapper.append(input);form.append(wrapper);
    }
    const submit=element('button',order.shipment?'Update tracking':'Record dispatch');
    form.append(submit);section.append(form);
    form.addEventListener('submit',async event=>{
        event.preventDefault();
        submit.disabled=true;
        try{
            await api('/orders/'+order.id+'/shipment',Object.fromEntries(new FormData(form)));
            await showOrder(order.id);
        }catch(error){$('orders-status').textContent=error.message;}
        finally{submit.disabled=false;}
    });
    if(order.shipment?.status==='dispatched'){
        const delivered=element('button','Mark delivered');
        delivered.addEventListener('click',async()=>{
            delivered.disabled=true;
            try{
                await api('/orders/'+order.id+'/shipment/delivered',{});
                await Promise.all([showOrder(order.id),loadOrders(currentPage)]);
            }catch(error){$('orders-status').textContent=error.message;}
            finally{delivered.disabled=false;}
        });
        section.append(delivered);
    }
}

async function showRefundRequests(order, detail) {
    const path = '/orders/' + order.id + '/refund-requests';
    const requests = await api(path);
    if (!requests.length) return;
    const panel = element('section');
    panel.append(element('h4','Customer refund requests'));
    function action(label, run) {
        const button = element('button',label);
        button.addEventListener('click',async () => {
            button.disabled = true;
            try {
                if (await run()) await showOrder(order.id);
            } catch (error) {
                $('orders-status').textContent = error.message;
            } finally {
                button.disabled = false;
            }
        });
        return button;
    }
    for (const entry of requests) {
        panel.append(element('p',money(entry.requested_cents) + ' ? ' + entry.reason));
        if (!entry.decided_at) {
            for (const approve of [true,false]) {
                panel.append(action(approve?'Approve request':'Decline request',async () => {
                    const note = window.prompt('Decision note visible to the customer');
                    if (!note?.trim()) return false;
                    const amount = approve ? window.prompt('Approved amount in CAD cents',entry.requested_cents) : null;
                    if (approve && (!amount || !/^[0-9]+$/.test(amount))) return false;
                    await api(path + '/' + entry.id,{approved_cents:approve?Number(amount):null,note});
                    return true;
                }));
            }
        } else {
            panel.append(element('p',entry.approved_cents ?
                'Approved ' + money(entry.approved_cents) + (entry.refund_status?' ? '+entry.refund_status:'') : 'Declined'));
            if (!entry.approved_cents || entry.refund_status) continue;
            const manual = order.payment_method !== 'stripe';
            panel.append(action(manual?'Record returned payment':'Issue approved Stripe refund',async () => {
                const prompt = manual ? 'Confirm ' + money(entry.approved_cents) + ' was already returned' :
                    'Issue approved Stripe refund of ' + money(entry.approved_cents);
                if (!window.confirm(prompt + '?')) return false;
                await api('/orders/' + order.id + '/refunds',{key:entry.id,request_id:entry.id,
                    amount_cents:entry.approved_cents,reason:entry.note,manual_returned:manual});
                return true;
            }));
        }
    }
    detail.append(panel);
}

function showRefunds(order, detail) {
    const section = element('section');
    const refunds = order.refunds ?? [];
    if (!refunds.length && (!order.can_refund || !['paid','fulfilled'].includes(order.status))) return;
    section.append(element('h4', 'Refunds'));
    detail.append(section);
    for (const refund of refunds) {
        section.append(element('p', money(refund.amount_cents) + ' · ' + refund.status.replaceAll('_', ' ')));
        if (refund.method !== 'stripe' || !order.can_reconcile
            || !['initiating','pending','requires_action'].includes(refund.status)) continue;
        const form = element('form');
        const label = element('label', 'Stripe refund ID');
        const reference = element('input');
        reference.value = refund.stripe_refund ?? '';
        reference.required = true;
        reference.maxLength = 183;
        label.append(reference);
        const button = element('button', 'Reconcile refund');
        form.append(label, button);
        form.addEventListener('submit', async event => {
            event.preventDefault();
            button.disabled = true;
            try {
                await api('/orders/' + order.id + '/refunds/' + refund.id, {provider_refund: reference.value.trim()});
                await showOrder(order.id);
            } catch (error) {
                $('orders-status').textContent = error.message;
            } finally { button.disabled = false; }
        });
        section.append(form);
    }
    const remaining = order.total_cents - refunds
        .filter(refund => !['failed','canceled'].includes(refund.status))
        .reduce((sum,refund) => sum + refund.amount_cents, 0);
    if (!order.can_refund || remaining <= 0 || !['paid','fulfilled'].includes(order.status)) return;
    const form = element('form');
    const amountLabel = element('label', 'Refund amount in CAD');
    const amount = element('input');
    Object.assign(amount, {type:'number', required:true, min:'0.01', max:(remaining/100).toFixed(2), step:'0.01', value:(remaining/100).toFixed(2)});
    if(['studio_credits','studio_digital'].includes(order.delivery_method)||order.design_stage==='deposit')amount.readOnly=true;
    amountLabel.append(amount);
    const reasonLabel = element('label', 'Reason');
    const reason = element('input');
    Object.assign(reason, {required:true, maxLength:500});
    reasonLabel.append(reason);
    const active = refunds.filter(row => !['failed','canceled'].includes(row.status));
    const hasScoped = active.some(row => row.allocation);
    const canAllocate = !active.some(row => !row.allocation) &&
        !active.some(row => row.allocation && row.status !== 'succeeded') && !order.delivery?.stripe_tax_calculation;
    const options = new Map();
    const scope = element('select');
    if (!hasScoped) scope.append(new Option('Order amount',''));
    const count = element('input');
    Object.assign(count,{type:'number',min:1,step:1,value:1});
    const countLabel = element('label','Units ');
    countLabel.hidden = true;
    countLabel.append(count);
    const scopedPrice = () => {
        const choice = options.get(scope.value);
        countLabel.hidden = !choice?.line;
        count.disabled = !choice?.line;
        if (!choice) {
            amount.readOnly = ['studio_credits','studio_digital'].includes(order.delivery_method) || order.design_stage==='deposit';
            return null;
        }
        amount.readOnly = true;
        if (!choice.line) {
            amount.value = ((order.shipping_cents+choice.tax)/100).toFixed(2);
            return {kind:'shipping'};
        }
        count.max = choice.line.quantity-choice.used;
        if (!count.checkValidity()) return null;
        const units = Number(count.value);
        const portion = n => Number(BigInt(choice.tax)*BigInt(n)/BigInt(choice.line.quantity));
        amount.value = ((units*choice.line.unit_cents+portion(choice.used+units)-portion(choice.used))/100).toFixed(2);
        return {kind:'line',line_id:choice.line.id,quantity:units};
    };
    if (canAllocate) {
        for (const line of order.items) {
            if (!['catalog_product','catalog_variant','catalog_customized','studio_model'].includes(line.origin)) continue;
            const used = active.filter(row => row.allocation?.line_id===line.id)
                .reduce((sum,row) => sum+row.allocation.quantity,0);
            const components = line.checkout_tax_evidence;
            const tax = order.tax_cents===0 ? 0 : components?.reduce((sum,value)=>sum+value.amount_cents,0);
            if (used>=line.quantity || tax==null || !line.unit_cents) continue;
            options.set(line.id,{line,used,tax});
            scope.append(new Option(line.specification.name ?? line.origin,line.id));
        }
        const freightTax = order.tax_cents===0 ? 0 : order.checkout_tax_evidence?.shipping_tax_cents;
        if (order.shipping_cents>0 && freightTax!=null && !active.some(row=>row.allocation?.kind==='shipping')) {
            options.set('shipping',{tax:freightTax});
            scope.append(new Option('Shipping charge','shipping'));
        }
    }
    if (!scope.options.length) return;
    if (options.size) {
        const label = element('label','Refund scope ');
        label.append(scope);
        form.append(label,countLabel);
        scope.addEventListener('change', () => { count.value=1; scopedPrice(); });
        count.addEventListener('input',scopedPrice);
        scopedPrice();
    }
    form.append(amountLabel, reasonLabel);
    const manual = order.payment_method !== 'stripe';
    const confirmed = element('input');
    if (manual) {
        const cashLabel = element('label', 'I have returned this payment to the customer');
        Object.assign(confirmed, {type:'checkbox', required:true});
        cashLabel.prepend(confirmed);
        form.append(cashLabel);
    }
    let key = crypto.randomUUID();
    form.addEventListener('input', () => { key = crypto.randomUUID(); });
    const button = element('button', manual ? 'Record manual refund' : 'Issue Stripe refund');
    form.append(button);
    form.addEventListener('submit', async event => {
        event.preventDefault();
        if (!confirm(button.textContent + ' for ' + money(Math.round(Number(amount.value)*100)) + '?')) return;
        button.disabled = true;
        try {
            await api('/orders/' + order.id + '/refunds', {
                key, amount_cents:Math.round(Number(amount.value)*100), reason:reason.value.trim(),
                manual_returned:manual && confirmed.checked,
                allocation:scopedPrice(),
            });
            await showOrder(order.id);
        } catch (error) {
            $('orders-status').textContent = error.message;
        } finally { button.disabled = false; }
    });
    section.append(form);
}

async function showStripeTax(id,detail){
    const section=element('section');
    section.append(element('h4','Stripe Tax ledger'));
    detail.append(section);
    const endpoint='/orders/'+id+'/stripe-tax';
    try{
        const records=await api(endpoint);
        if(!records.length)section.append(element('p','The tax record is queued after payment confirmation.'));
        for(const record of records){
            section.append(element('p',(record.refund_id?'Refund reversal':'Sale')+' · '
                +money(record.gross_cents)+' · '+record.state));
            if(record.provider_id) {
                section.append(element('p',record.provider_id+' · Tax '+money(record.tax_cents)));
                continue;
            }
            const form=element('form');
            const label=element('label','Verified Stripe Tax transaction ID');
            const field=element('input');
            field.required=true;
            field.pattern='tax_[A-Za-z0-9]+';
            field.maxLength=184;
            label.append(field);
            const submit=element('button','Reconcile tax record');
            form.append(label,submit);
            section.append(form);
            form.addEventListener('submit',async event=>{
                event.preventDefault();
                submit.disabled=true;
                try{
                    await api(endpoint+'/'+record.id,{provider_id:field.value.trim()});
                    await showOrder(id);
                }catch(error){$('orders-status').textContent=error.message;}
                finally{submit.disabled=false;}
            });
        }
    }catch(error){section.append(element('p',error.message));}
}

async function showStripe(id, detail) {
    const section = element('section');
    section.append(element('h4', 'Stripe payment'));
    detail.append(section);
    let payment;
    try {
        payment = await api('/orders/' + id + '/stripe');
    } catch (error) {
        section.append(element('p', error.message));
        return;
    }
    section.append(element('p', payment.status));
    const events = element('ul');
    for (const event of payment.events) {
        events.append(element('li', event.event_type + ' · ' + new Date(event.received_at).toLocaleString()));
    }
    section.append(events);
    if (!['creating', 'open'].includes(payment.status)) return;
    const form = element('form');
    const label = element('label', 'Stripe Checkout Session ID');
    const field = element('input');
    field.value = payment.session ?? '';
    field.required = true;
    field.maxLength = 188;
    label.append(field);
    const submit = element('button','Reconcile with Stripe');
    submit.type = 'submit';
    form.append(label, submit);
    form.addEventListener('submit', async event => {
        event.preventDefault();
        submit.disabled = true;
        try {
            await api('/orders/' + id + '/stripe', { session: field.value.trim() });
            await Promise.all([showOrder(id), loadOrders(currentPage)]);
        } catch (error) {
            $('orders-status').textContent = error.message;
        } finally {
            submit.disabled = false;
        }
    });
    section.append(form);
}

async function stripeSettings() {
    const form = $('stripe-settings');
    try {
        const settings = await api('/commerce/stripe');
        form.elements.enabled.checked = settings.enabled;
        form.elements.enabled.disabled = !settings.configured && !settings.enabled;
        $('stripe-connection').disabled = !settings.configured;
        $('stripe-status').textContent = settings.configured
            ? (settings.livemode ? 'Live mode. Stripe payments and refunds move real funds.' : 'Test mode.')
            : 'Set the Stripe API key and webhook secret on the server.';
        form.hidden = false;
    } catch (error) {
        $('stripe-status').textContent = error.message;
    }
}

$('stripe-settings').addEventListener('submit', async event => {
    event.preventDefault();
    const submit = event.submitter;
    submit.disabled = true;
    try {
        await api('/commerce/stripe', { enabled: event.currentTarget.elements.enabled.checked });
        $('stripe-status').textContent = 'Stripe settings saved.';
    } catch (error) {
        $('stripe-status').textContent = error.message;
    } finally {
        submit.disabled = false;
    }
});

$('stripe-connection').addEventListener('click', async event => {
    const button = event.currentTarget;
    button.disabled = true;
    try {
        await api('/commerce/stripe/connection', {});
        $('stripe-status').textContent = 'Stripe connection succeeded.';
    } catch (error) {
        $('stripe-status').textContent = error.message;
    } finally {
        button.disabled = false;
    }
});

loadPolicy();
loadOrders(1);
stripeSettings();


const restrictionsPath = '/commerce/payment-restrictions';
const restrictionPanel = $('payment-restrictions');
const restrictionForm = $('payment-restriction-form');
const restrictionStatus = $('payment-restriction-status');

async function loadPaymentRestrictions() {
    const rules = await api(restrictionsPath);
    $('payment-restriction-list').replaceChildren(...rules.map(rule => {
        const conditions = Object.entries(rule)
            .filter(([key,value]) => !['id','method','reason'].includes(key) && value !== null)
            .map(([key,value]) => key.replaceAll('_',' ') + ' ' + value);
        const row = element('li',[rule.method.replaceAll('_',' '), ...conditions, rule.reason].join(' ? '));
        const remove = element('button','Remove');
        remove.type = 'button';
        remove.addEventListener('click',async () => {
            remove.disabled = true;
            try {
                const response = await fetch('/api/admin' + restrictionsPath + '/' + rule.id,{method:'DELETE'});
                if (!response.ok) throw new Error('Could not remove restriction.');
                await loadPaymentRestrictions();
            } catch (error) {
                restrictionStatus.textContent = error.message;
                remove.disabled = false;
            }
        });
        row.append(' ',remove);
        return row;
    }));
    restrictionForm.hidden = false;
}
restrictionPanel.addEventListener('toggle', () => {
    if (restrictionPanel.open) loadPaymentRestrictions().catch(error => { restrictionStatus.textContent = error.message; });
});
restrictionForm.addEventListener('submit',async event => {
    event.preventDefault();
    const values = Object.fromEntries(new FormData(restrictionForm));
    for (const key of Object.keys(values)) if (values[key] === '') values[key] = null;
    for (const key of ['min_cents','max_cents']) if (values[key] !== null) values[key] = Number(values[key]);
    if (values.includes_digital !== null) values.includes_digital = values.includes_digital === 'true';
    const submit = restrictionForm.querySelector('button');
    submit.disabled = true;
    try {
        await api(restrictionsPath,{id:crypto.randomUUID(),...values});
        restrictionForm.reset();
        restrictionStatus.textContent = 'Restriction saved.';
        await loadPaymentRestrictions();
    } catch (error) {
        restrictionStatus.textContent = error.message;
    } finally {
        submit.disabled = false;
    }
});

const evidenceRetentionPath = '/commerce/payment-evidence-retention';
const evidenceRetentionPanel = $('payment-evidence-retention');
const evidenceRetentionForm = $('payment-evidence-retention-form');
const evidenceRetentionStatus = $('payment-evidence-retention-status');
evidenceRetentionPanel.addEventListener('toggle',async () => {
    if (!evidenceRetentionPanel.open) return;
    try {
        const settings = await api(evidenceRetentionPath);
        evidenceRetentionForm.elements.days.value = settings.days ?? '';
        evidenceRetentionForm.hidden = false;
    } catch (error) {
        evidenceRetentionStatus.textContent = error.message;
    }
});
evidenceRetentionForm.addEventListener('submit',async event => {
    event.preventDefault();
    const days = evidenceRetentionForm.elements.days.value;
    if (days && !window.confirm('Enable automatic removal of eligible payment evidence photographs?')) return;
    const submit = evidenceRetentionForm.querySelector('button');
    submit.disabled = true;
    try {
        await api(evidenceRetentionPath,{days:days ? Number(days) : null});
        evidenceRetentionStatus.textContent = 'Retention policy saved.';
    } catch (error) {
        evidenceRetentionStatus.textContent = error.message;
    } finally {
        submit.disabled = false;
    }
});
