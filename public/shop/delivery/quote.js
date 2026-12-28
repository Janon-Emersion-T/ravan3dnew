import { $, api, button, formAction, money, node, show } from '/studio/ui.js';

const endpoint = '/api/checkout/delivery/quote';
const params = new URLSearchParams(location.search);
const source = [...params].filter(([key]) => ['customization', 'manufacturing'].includes(key));
const form = $('delivery');
const review = $('review');
let pending;

async function load() {
    if (source.length !== 1) throw Error('Select a current quote to review delivery.');
    const [addresses, cart] = await Promise.all([api('/api/account/addresses'), api('/api/cart')]);
    if (!addresses.length) throw Error('Add a Canadian shipping address to continue.');
    for (const address of addresses) {
        const text = [address.label, address.line1, address.city, address.province, address.postal_code].join(', ');
        $('shipping').add(new Option(text, address.id));
        $('billing').add(new Option(text, address.id));
    }
    $('include-cart-label').hidden = !cart.items.length;
    form.hidden = false;
}

form.oninput = () => review.replaceChildren();
const deliverySelection = () => new URLSearchParams([...source, ...[...new FormData(form)].filter(([, value]) => value)]);
formAction(form, async () => {
    review.replaceChildren();
    const selection = deliverySelection();
    const { quote, quote_version } = await api(endpoint + '?' + selection);
    if (deliverySelection().toString() !== selection.toString()) return;
    if (!pending || pending.quote_version !== quote_version) {
        pending = { ...Object.fromEntries(selection), quote_version, key: crypto.randomUUID() };
        if (selection.has('include_cart')) pending.include_cart = true;
    }
    const order = pending;
    review.append(node('h2', quote.carrier), node('p', quote.zone_name));
    if (quote.quote_with_cart) review.append(node('p', 'Physical cart items included'));
    review.append(node('p', 'Subtotal ' + money(quote.subtotal_cents)),
        node('p', 'Delivery ' + money(quote.shipping_cents)));
    if (quote.promotion) review.append(node('p', 'Discount ' + money(quote.promotion.discount_cents)));
    for (const tax of quote.taxes) review.append(node('p', tax.name + ' ' + money(tax.amount_cents)));
    review.append(node('p', 'Total ' + money(quote.total_cents)),
        button('Place delivery order', async () => {
            const placed = await api(endpoint, { method: 'POST', body: order });
            location.assign('/shop/?order=' + placed.id);
        }), button('Save quotation to cart', async () => {
            const [kind, id] = source[0];
            await api('/api/cart/offers/' + kind + '/' + encodeURIComponent(id), {method:'PUT', body:{saved:true}});
            show('Quotation saved to your cart.');
        }));
});
load().catch(error => show(error.message, true));
