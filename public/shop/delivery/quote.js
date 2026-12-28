import { $, api, button, formAction, money, node, show } from '/studio/ui.js';

const endpoint = '/api/checkout/delivery/quote';
const params = new URLSearchParams(location.search);
const source = [...params].filter(([key]) => ['customization', 'manufacturing'].includes(key));
const form = $('delivery');
const review = $('review');
let pending;

async function load() {
    if (source.length !== 1) throw Error('Select a current quote to review delivery.');
    const addresses = await api('/api/account/addresses');
    if (!addresses.length) throw Error('Add a Canadian shipping address to continue.');
    for (const address of addresses) {
        const text = [address.label, address.line1, address.city, address.province, address.postal_code].join(', ');
        $('shipping').add(new Option(text, address.id));
        $('billing').add(new Option(text, address.id));
    }
    form.hidden = false;
}

form.oninput = () => review.replaceChildren();
formAction(form, async () => {
    review.replaceChildren();
    const selection = new URLSearchParams([...source, ...[...new FormData(form)].filter(([, value]) => value)]);
    const { quote, quote_version } = await api(endpoint + '?' + selection);
    if (!pending || pending.quote_version !== quote_version) {
        pending = { ...Object.fromEntries(selection), quote_version, key: crypto.randomUUID() };
    }
    const order = pending;
    review.append(node('h2', quote.carrier), node('p', quote.zone_name),
        node('p', 'Subtotal ' + money(quote.subtotal_cents)),
        node('p', 'Delivery ' + money(quote.shipping_cents)));
    if (quote.promotion) review.append(node('p', 'Discount ' + money(quote.promotion.discount_cents)));
    for (const tax of quote.taxes) review.append(node('p', tax.name + ' ' + money(tax.amount_cents)));
    review.append(node('p', 'Total ' + money(quote.total_cents)),
        button('Place delivery order', async () => {
            const placed = await api(endpoint, { method: 'POST', body: order });
            location.assign('/shop/?order=' + placed.id);
        }));
});
load().catch(error => show(error.message, true));
