import { $, api, formAction, link, money, node, show } from '/studio/ui.js';

let query = new URLSearchParams();
let page = 0;

function card(item) {
    const article = node('article');
    const terms = node('details');
    terms.append(node('summary', 'License terms'), node('p', item.license_terms, 'product-description'));
    article.append(node('h2', item.title), node('p', item.description, 'product-description'),
        node('p', money(item.price_cents) + (item.membership_discount ? ' · Member pricing available' : '')),
        node('p', item.license + ' license · ' + item.max_downloads + ' downloads within ' + item.entitlement_days + ' days'),
        terms, link('Review purchase', '/studio/digital/?listing=' + item.id));
    return article;
}

async function load(filters, index) {
    const params = new URLSearchParams(filters);
    params.set('page', index);
    const data = await api('/api/catalog/digital?' + params);
    $('listings').replaceChildren(...data.items.map(card));
    query = filters;
    page = index;
    $('previous').disabled = page === 0;
    $('next').disabled = !data.more;
    show(data.items.length ? 'Page ' + (page + 1) : 'No matching digital models.');
}

formAction($('filter'), form => load(new URLSearchParams([...new FormData(form)].filter(([, value]) => value)), 0));
$('previous').onclick = () => load(query, page - 1).catch(error => show(error.message, true));
$('next').onclick = () => load(query, page + 1).catch(error => show(error.message, true));
load(query, 0).catch(error => show(error.message, true));
