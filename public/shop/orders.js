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
    let attempt;

    function element(tag, value) {
        const node = document.createElement(tag);
        if (value !== undefined) node.textContent = value;
        return node;
    }

    async function request(endpoint, data) {
        const options = { cache: 'no-store' };
        if (data !== undefined) {
            options.method = 'POST';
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
                row.append(link, ' · ' + describe[order.status]);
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
                    ? 'Awaiting payment on collection' : describe[order.status]),
                element('p', 'Order ' + order.id),
                lines,
                element('p', 'Subtotal ' + money(order.subtotal_cents)),
                element('p', 'Tax ' + money(order.tax_cents)),
                element('p', 'Total ' + money(order.total_cents)),
                element('p', order.location),
                element('p', order.instructions),
            );
            if (order.status === 'awaiting_payment') {
                const stripe = order.payment_method === 'stripe';
                if (!stripe) orderPane.append(element('p', 'Hold ends ' + new Date(order.expires_at).toLocaleString()));
                if (order.stripe_online) {
                    const pay = element('button', stripe ? 'View Stripe test checkout' : 'Pay with Stripe in test mode');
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
                orderPane.append(cancel);
            }
            if (order.refunds?.length) {
                const refunds = element('ul');
                for (const refund of order.refunds) {
                    refunds.append(element('li', money(refund.amount_cents) + ' · ' + refund.status.replaceAll('_', ' ')));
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
    document.getElementById('review-checkout').addEventListener('click', review);
    document.addEventListener('cart:rendered', ({ detail }) => {
        checkout.hidden = !detail.length || detail.some(item => !item.available);
        document.getElementById('checkout-details').replaceChildren();
        attempt = undefined;
    });
})();
