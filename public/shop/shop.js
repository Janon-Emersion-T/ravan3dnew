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

async function cartRequest(path, item) {
    const options = { cache: 'no-store' };
    if (item) {
        options.method = 'PUT';
        options.headers = { 'Content-Type': 'application/json' };
        options.body = JSON.stringify(item);
    }
    const response = await fetch('/api/cart' + path, options);
    if (response.status === 401) {
        const login = element('a', 'Sign in');
        login.href = '/login/?next=' + encodeURIComponent(location.pathname + location.search);
        message.replaceChildren(login, ' to use your cart.');
        return null;
    }
    if (!response.ok) {
        const error = await response.json().catch(() => ({}));
        throw new Error(error.error ?? 'Your cart could not be updated.');
    }
    return response.status === 204 ? true : response.json();
}

function quantityInput(value) {
    const input = element('input');
    input.type = 'number';
    input.min = '1';
    input.max = '99';
    input.step = '1';
    input.required = true;
    input.value = value;
    return input;
}

function cartControls(product, variant) {
    const form = element('form');
    const quantity = quantityInput(1);
    const label = element('label', 'Quantity');
    label.append(quantity);
    const submit = element('button', 'Set cart quantity');
    submit.type = 'submit';
    form.append(label, submit);
    form.addEventListener('submit', async event => {
        event.preventDefault();
        submit.disabled = true;
        try {
            if (await cartRequest('/items/' + product.id, {
                variant_id: variant?.id ?? null,
                quantity: Number(quantity.value),
            })) {
                const link = element('a', 'View cart');
                link.href = '/shop/?cart=1';
                message.replaceChildren('Cart updated. ', link);
            }
        } catch (error) {
            message.textContent = error.message;
        } finally {
            submit.disabled = false;
        }
    });
    return form;
}

async function showCart(status) {
    $('shop-title').textContent = 'Your cart';
    document.title = 'Cart | Ravan3D';
    $('browse-shop').hidden = false;
    $('view-cart').hidden = true;
    message.textContent = 'Loading your cart…';
    const container = $('cart-lines');
    try {
        const cart = await cartRequest('');
        if (!cart) return;
        container.replaceChildren();
        for (const item of cart.items) {
            const row = element('article');
            const heading = element('h2', item.name + (item.variant_name ? ' · ' + item.variant_name : ''));
            if (item.slug) {
                const link = element('a', heading.textContent);
                link.href = '/shop/?product=' + encodeURIComponent(item.slug);
                heading.replaceChildren(link);
            }
            const form = element('form');
            const label = element('label', 'Quantity');
            const quantity = quantityInput(item.quantity);
            label.append(quantity);
            const save = element('button', 'Update quantity');
            save.type = 'submit';
            const remove = element('button', 'Remove');
            remove.type = 'button';
            async function change(count) {
                save.disabled = true;
                remove.disabled = true;
                try {
                    if (await cartRequest('/items/' + item.product_id, {
                        variant_id: item.variant_id,
                        quantity: count,
                    })) await showCart('Cart updated.');
                } catch (error) {
                    message.textContent = error.message;
                } finally {
                    save.disabled = false;
                    remove.disabled = false;
                }
            }
            form.addEventListener('submit', event => {
                event.preventDefault();
                change(Number(quantity.value));
            });
            remove.addEventListener('click', () => change(0));
            form.append(label, save, remove);
            const summary = item.available
                ? money.format(item.unit_cents / 100) + ' each' +
                    (item.original_unit_cents>item.unit_cents?' with membership':'')
                : 'This option or quantity is unavailable.';
            row.append(heading, element('p', summary), form);
            container.append(row);
        }
        const savedTypes = {
            customization: ['Customization quotation', '/shop/delivery/?customization='],
            manufacturing: ['Manufacturing quotation', '/shop/delivery/?manufacturing='],
            public_digital: ['Public digital license', '/studio/digital/?listing='],
            private_digital: ['Private digital license', '/studio/digital/?version='],
        };
        if (cart.saved_offers?.length) container.append(element('h2', 'Saved offers for individual checkout'));
        for (const {kind, source_id: id} of cart.saved_offers ?? []) {
            const [label, href] = savedTypes[kind];
            const row = element('article');
            const review = element('a', 'Review purchase');
            review.href = href + encodeURIComponent(id);
            const remove = element('button', 'Remove');
            remove.type = 'button';
            remove.addEventListener('click', async () => {
                remove.disabled = true;
                try {
                    if (await cartRequest('/offers/' + kind + '/' + id, {saved:false})) await showCart('Cart updated.');
                } catch (error) {
                    message.textContent = error.message;
                } finally {
                    remove.disabled = false;
                }
            });
            row.append(element('h2', label), review, remove);
            container.append(row);
        }
        $('cart').hidden = false;
        $('cart-subtotal').textContent = cart.items.length
            ? 'Subtotal for available items: ' + money.format(cart.subtotal_cents / 100)
            : '';
        message.textContent = cart.items.length || cart.saved_offers?.length ? (status ?? '') : 'Your cart is empty.';
        document.dispatchEvent(new CustomEvent('cart:rendered', { detail: cart.items }));
    } catch (error) {
        message.textContent = error.message;
    }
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
            if (option.in_stock || option.made_to_order) {
                offer.append(cartControls(product, option === product ? null : option));
            }
            if (product.studio_enabled) {
                const advanced = element('a', 'Request advanced modification');
                const params = new URLSearchParams({ product: product.id });
                if (option !== product) params.set('variant', option.id);
                advanced.href = '/studio/?' + params;
                offer.append(advanced);
            }
            document.dispatchEvent(new CustomEvent('catalog:offer-selected', { detail: { product, offer: option } }));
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

if (url.searchParams.get('cart') === '1') {
    showCart();
} else if (['order', 'orders', 'requests'].some(key => url.searchParams.has(key))) {
    // Dedicated scripts load orders and customization requests.
} else if (slug) {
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
