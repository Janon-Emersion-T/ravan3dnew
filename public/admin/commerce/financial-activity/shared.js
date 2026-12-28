import { $, api, formAction, node, show, money } from '/studio/ui.js';

const endpoint = '/api/admin/commerce/shared-expenses';
const project = $('shared-project');
const form = $('shared-post');
const fields = form.elements;
let sources;
let pending;

function selectSource() {
    const source = sources.get(fields.source.value);
    const design = Boolean(source?.design);
    $('shared-design').hidden = !design;
    $('shared-rate').hidden = (design ? fields.currency.value.toUpperCase() : source?.currency) === 'CAD';
    for (const line of form.querySelectorAll('[name="line"]')) {
        line.disabled = (design || source?.kind === 'design') && line.dataset.origin !== 'studio_design';
        line.checked = Boolean(source?.allocations?.some(a => a.line_id === line.value));
    }
    fields.rate.value = source?.rate ?? '';
    fields.rate_on.value = source?.rate_on ?? '';
    fields.rate_source.value = source?.rate_source ?? '';
}

async function load() {
    form.hidden = true;
    const data = await api(endpoint + '?' + new URLSearchParams(new FormData(project)));
    sources = new Map();
    const history = $('shared-history');
    history.replaceChildren();
    fields.source.replaceChildren(new Option('Choose source', ''));
    const superseded = new Set(data.history.map(e => e.previous));
    const allocated = new Set(data.history.map(e => e.usage_id));
    function option(label, source) {
        const key = String(sources.size);
        sources.set(key, source);
        fields.source.add(new Option(label, key));
    }
    for (const u of data.usage) {
        if (allocated.has(u.id)) continue;
        const label = [u.provider, u.operation, u.status, u.id, u.provider_currency, u.provider_cost ?? 'Unknown'].join(' ');
        history.append(node('p', 'Unresolved · ' + label));
        if (u.provider_cost && u.provider_currency && ['accounted', 'released'].includes(u.status)) {
            option(label, { usage_id: u.id, currency: u.provider_currency.toUpperCase() });
        }
    }
    for (const request of data.design_requests) option('Professional design ' + request, { design: request });
    for (const e of data.history) {
        const label = [e.reference, e.currency, e.original_amount, money(e.cad_cents)].join(' ');
        const details = node('details');
        details.append(node('summary', (superseded.has(e.id) ? 'Superseded · ' : '') + label),
            node('p', [e.id, e.rate, e.rate_source, e.rate_on, e.note].filter(Boolean).join(' · ')));
        if (!e.allocations.length) details.append(node('p', 'Unallocated'));
        for (const a of e.allocations) details.append(node('p', a.line_id + ' · ' + money(a.cents)));
        history.append(details);
        if (!superseded.has(e.id)) option('Correct ' + label, { ...e, previous: e.id });
    }
    const lines = $('shared-lines');
    lines.replaceChildren(lines.querySelector('legend'));
    for (const l of data.lines) {
        const label = node('label', l.origin + ' · ' + l.line_id + ' · ' + money(l.weight));
        const box = node('input');
        box.type = 'checkbox';
        box.name = 'line';
        box.value = l.line_id;
        box.dataset.origin = l.origin;
        label.prepend(box);
        lines.append(label);
    }
    form.reset();
    form.hidden = !sources.size;
    selectSource();
}

fields.source.onchange = selectSource;
fields.currency.onchange = selectSource;
formAction(project, load);
formAction(form, async () => {
    const source = sources.get(fields.source.value);
    const values = new FormData(form);
    const body = { note: values.get('note'), lines: values.getAll('line') };
    if (source.previous) body.previous = source.previous;
    else if (source.design) body.design = { request: source.design, reference: values.get('reference'),
        amount: values.get('amount'), currency: values.get('currency').toUpperCase() };
    else body.usage_id = source.usage_id;
    if (!$('shared-rate').hidden) body.exchange = { rate: values.get('rate'), source: values.get('rate_source'),
        effective_on: values.get('rate_on') };
    const key = JSON.stringify(body);
    if (pending?.key !== key) pending = { key, id: crypto.randomUUID() };
    await api(endpoint, { method: 'POST', body: { ...body, id: pending.id } });
    pending = null;
    await load();
    show('Shared expense recorded.');
});
