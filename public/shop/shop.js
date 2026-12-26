'use strict';

const $ = id => document.getElementById(id);
const money = new Intl.NumberFormat('en-CA', { style: 'currency', currency: 'CAD' });
const url = new URL(window.location.href);
const slug = url.searchParams.get('product');
const filters = $('shop-filters');
const products = $('products');
const message = $('message');
let page = 1;
let pending;
let debounce;

function element(tag, value) {
    const node = document.createElement(tag);
    if (value !== undefined) node.textContent = value;
    return node;
}

function photo(product) {
    const image = element('img');
    image.src = product.image_url;
    image.alt = product.name;
    image.loading = 'lazy';
    return image;
}

function availability(product) {
    if (product.made_to_order) return 'Made to order';
    if (product.in_stock) return 'In stock';
    return product.variant_available ? 'Options available' : 'Out of stock';
}

function price(product) {
    const line = element('p', money.format((product.sale_cents ?? product.price_cents) / 100));
    if (product.sale_cents !== null) {
        line.prepend(element('s', money.format(product.price_cents / 100)), ' ');
    }
    return line;
}

function card(product) {
    const article = element('article');
    const heading = element('h2');
    const link = element('a', product.name);
    const target = new URL(window.location.href);
    target.searchParams.set('product', product.slug);
    link.href = target.href;
    heading.append(link);
    if (product.image_url) article.append(photo(product));
    article.append(heading, price(product), element('p', availability(product)));
    return article;
}

async function read(path, signal) {
    const response = await fetch(path, { cache: 'no-store', signal });
    if (response.status === 404) throw new Error('This product is unavailable.');
    if (!response.ok) throw new Error('The Shop could not load. Please try again.');
    return response.json();
}

async function browse() {
    pending?.abort();
    const controller = new AbortController();
    pending = controller;
    const parameters = new URLSearchParams(new FormData(filters));
    if (!parameters.get('category')) parameters.delete('category');
    parameters.set('page', page);
    url.search = parameters;
    history.replaceState(null, '', url);
    message.textContent = 'Loading products…';
    products.setAttribute('aria-busy', 'true');
    $('previous-page').disabled = true;
    $('next-page').disabled = true;
    try {
        const data = await read('/api/catalog/browse?' + parameters, controller.signal);
        if (controller !== pending) return;
        const selected = parameters.get('category');
        $('filter').replaceChildren(new Option('All', ''));
        for (const category of data.categories) {
            $('filter').add(new Option(category.name, category.id));
        }
        $('filter').value = selected ?? '';
        if ($('filter').value === '') $('filter').selectedIndex = 0;
        products.replaceChildren(...data.items.map(card));
        $('pagination').hidden = page === 1 && !data.has_more;
        $('previous-page').disabled = page === 1;
        $('next-page').disabled = !data.has_more;
        message.textContent = data.items.length ? 'Page ' + data.page : 'No published products match.';
    } catch (error) {
        if (controller !== pending || error.name === 'AbortError') return;
        products.replaceChildren();
        $('previous-page').disabled = page === 1;
        $('pagination').hidden = page === 1;
        message.textContent = error.message;
    } finally {
        if (controller === pending) products.removeAttribute('aria-busy');
    }
}

function editFilters(event) {
    event?.preventDefault();
    clearTimeout(debounce);
    page = 1;
    browse();
}

async function detail() {
    url.searchParams.delete('product');
    $('browse-shop').href = url.href;
    $('browse-shop').hidden = false;
    message.textContent = 'Loading product…';
    try {
        const product = await read('/api/catalog/products/' + encodeURIComponent(slug));
        $('shop-title').textContent = product.name;
        document.title = product.name + ' | Ravan3D';
        const content = $('product-detail');
        const selection = element('div');
        const offer = element('div');
        const description = element('p', product.description);
        description.className = 'product-description';

        function showOffer(option) {
            const facts = element('dl');
            for (const [label, value] of [
                ['SKU', option.sku],
                ['Category', product.category],
                ['Dimensions', [option.height_mm, option.width_mm, option.depth_mm].join(' × ') + ' mm (H × W × D)'],
                ['Product weight', option.weight_g + ' g'],
                ['Material', option.material],
                ['Colour', option.color],
                ['Finish', option.finish],
                ['Strength', option.strength],
            ]) {
                if (value) facts.append(element('dt', label), element('dd', value));
            }
            offer.replaceChildren();
            if (option.image_url) offer.append(photo(option));
            offer.append(price(option), element('p', availability(option)), facts);
        }

        if (product.variants.length) {
            const label = element('label', 'Product option');
            const select = element('select');
            select.add(new Option('Standard · ' + availability(product), ''));
            for (const variant of product.variants) {
                select.add(new Option(variant.name + ' · ' + availability(variant), variant.id));
            }
            select.addEventListener('change', () => {
                showOffer(product.variants.find(variant => variant.id === select.value) ?? product);
            });
            label.append(select);
            selection.append(label);
        }
        showOffer(product);
        content.append(description, selection, offer);
        content.hidden = false;
        message.textContent = '';
    } catch (error) {
        message.textContent = error.message;
    }
}

if (slug) {
    detail();
} else {
    $('search').value = url.searchParams.get('q') ?? '';
    const sort = url.searchParams.get('sort');
    if (Array.from($('sort').options).some(option => option.value === sort)) $('sort').value = sort;
    const category = url.searchParams.get('category');
    if (category && /^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/i.test(category)) {
        $('filter').add(new Option('Selected category', category, true, true));
    }
    const requestedPage = Number(url.searchParams.get('page'));
    if (Number.isInteger(requestedPage) && requestedPage > 0 && requestedPage <= 10000) {
        page = requestedPage;
    }
    filters.hidden = false;
    filters.addEventListener('submit', editFilters);
    filters.addEventListener('change', editFilters);
    $('search').addEventListener('input', () => {
        pending?.abort();
        clearTimeout(debounce);
        debounce = setTimeout(editFilters, 250);
    });
    $('previous-page').addEventListener('click', () => { page -= 1; browse(); });
    $('next-page').addEventListener('click', () => { page += 1; browse(); });
    browse();
}
