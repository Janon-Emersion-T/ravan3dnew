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
            const fulfillment = spec.made_to_order ? 'Make to order' : 'Reserved stock';
            items.append(element('li', item.quantity + ' × ' + label + ' · ' + fulfillment));
        }
        detail.replaceChildren(
            element('h3', order.id),
            element('p', statuses[order.status] + ' · ' + money(order.total_cents)),
            element('p', 'Collection ' + order.location),
            items,
        );
        const actions = order.status === 'awaiting_payment'
            ? (order.payment_method === 'cash_on_collection'
                ? [['confirm_payment', 'Confirm cash received'], ['cancel', 'Cancel order']] : [])
            : order.status === 'paid' ? [['fulfill', 'Mark collected']] : [];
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
        if (order.payment_method === 'stripe' && order.can_reconcile) await showStripe(id, detail);
        showRefunds(order, detail);
    } catch (error) {
        $('orders-status').textContent = error.message;
    }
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
    amountLabel.append(amount);
    const reasonLabel = element('label', 'Reason');
    const reason = element('input');
    Object.assign(reason, {required:true, maxLength:500});
    reasonLabel.append(reason);
    form.append(amountLabel, reasonLabel);
    const cash = order.payment_method === 'cash_on_collection';
    const confirmed = element('input');
    if (cash) {
        const cashLabel = element('label', 'I have returned this cash to the customer');
        Object.assign(confirmed, {type:'checkbox', required:true});
        cashLabel.prepend(confirmed);
        form.append(cashLabel);
    }
    let key = crypto.randomUUID();
    form.addEventListener('input', () => { key = crypto.randomUUID(); });
    const button = element('button', cash ? 'Record cash refund' : 'Issue Stripe test refund');
    form.append(button);
    form.addEventListener('submit', async event => {
        event.preventDefault();
        if (!confirm(button.textContent + ' for ' + money(Math.round(Number(amount.value)*100)) + '?')) return;
        button.disabled = true;
        try {
            await api('/orders/' + order.id + '/refunds', {
                key, amount_cents:Math.round(Number(amount.value)*100), reason:reason.value.trim(),
                cash_returned:cash && confirmed.checked,
            });
            await showOrder(order.id);
        } catch (error) {
            $('orders-status').textContent = error.message;
        } finally { button.disabled = false; }
    });
    section.append(form);
}

async function showStripe(id, detail) {
    const section = element('section');
    section.append(element('h4', 'Stripe test payment'));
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
        $('stripe-status').textContent = settings.configured ? '' : 'Set the Stripe test key and webhook secret on the server.';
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
        $('stripe-status').textContent = 'Stripe test connection succeeded.';
    } catch (error) {
        $('stripe-status').textContent = error.message;
    } finally {
        button.disabled = false;
    }
});

loadPolicy();
loadOrders(1);
stripeSettings();
