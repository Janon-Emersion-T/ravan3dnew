'use strict';

(() => {
    const panel = document.getElementById('model-preview');
    const trigger = document.getElementById('load-model-preview');
    const reset = document.getElementById('reset-model-preview');
    const view = document.getElementById('model-view');
    const status = document.getElementById('model-preview-status');
    let active;
    let viewer;
    let product;
    let offer;
    let dimensions;

    function display() {
        if (!viewer) return;
        const factor = dimensions.map((value, index) => {
            const base = [product.height_mm, product.width_mm, product.depth_mm][index];
            return Math.max(0.1, Math.min(10, value / base));
        });
        viewer.scale(...factor);
        status.textContent = 'Visual preview · ' + dimensions.join(' × ') + ' mm (H × W × D)';
    }

    document.addEventListener('catalog:offer-selected', ({ detail }) => {
        product = detail.product;
        offer = detail.offer;
        dimensions = [offer.height_mm, offer.width_mm, offer.depth_mm];
        panel.hidden = !product.has_preview;
        display();
    });

    document.addEventListener('catalog:customization-preview', event => {
        if (!offer || event.detail.sku !== offer.sku) return;
        dimensions = event.detail.dimensions_mm;
        display();
    });
    document.addEventListener('catalog:customization-reset', () => {
        if (!offer) return;
        dimensions = [offer.height_mm, offer.width_mm, offer.depth_mm];
        display();
    });

    trigger.addEventListener('click', async () => {
        if (!product || active) return;
        active = new AbortController();
        const signal = active.signal;
        trigger.disabled = true;
        view.hidden = false;
        status.textContent = 'Loading 3D preview…';
        try {
            const module = await import('/shop/model-viewer.js');
            viewer = await module.mount(view, '/api/catalog/previews/' + product.id, signal);
            reset.hidden = false;
            trigger.hidden = true;
            display();
        } catch (error) {
            if (signal.aborted) return;
            active = undefined;
            view.hidden = true;
            status.textContent = error.message;
        } finally {
            trigger.disabled = false;
        }
    });

    reset.addEventListener('click', () => viewer?.reset());
    window.addEventListener('pagehide', event => {
        if (event.persisted) return;
        active?.abort();
    });
})();
