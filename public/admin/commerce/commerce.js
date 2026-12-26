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
            ? [['confirm_payment', 'Confirm cash received'], ['cancel', 'Cancel order']]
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

loadPolicy();
loadOrders(1);
