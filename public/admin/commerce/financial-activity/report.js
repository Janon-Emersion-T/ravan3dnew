import { $, api, formAction, node, show } from '/studio/ui.js';

const endpoint = '/api/admin/commerce/financial-activity';
const form = $('filters');
const today = new Date().toISOString().slice(0, 10);
form.elements.start.value = today.slice(0, 8) + '01';
form.elements.end.value = today;
form.elements.start.max = today;
form.elements.end.max = today;
const labels = { sale: 'Sale', refund: 'Refund', discount: 'Promotion discount', manufacturing_expense: 'Manufacturing expense', provider_expense: 'Provider expense', order_expense: 'Order expense',
    catalog: 'Catalog', customized: 'Customized product', studio_manufacturing: 'Studio manufacturing', design: 'Professional design',
    digital: 'Digital product', credits: 'Generation credits', membership: 'Membership', mixed: 'Mixed order' };

function amount(value, currency) {
    if (value === null) return 'Unknown';
    const micros = BigInt(value);
    const magnitude = micros < 0n ? -micros : micros;
    const remainder = (magnitude % 1000000n).toString().padStart(6, '0').replace(/0{1,4}$/, '');
    return `${currency} ${micros < 0n ? '-' : ''}${(magnitude / 1000000n).toLocaleString('en-CA')}.${remainder}`;
}

function table(target, labels, data) {
    if (!data.length) {
        $(target).replaceChildren(node('p', 'No activity matches these filters.'));
        return;
    }
    const grid = node('table');
    const header = grid.createTHead().insertRow();
    for (const label of labels) {
        const heading = node('th', label);
        heading.scope = 'col';
        header.append(heading);
    }
    const body = grid.createTBody();
    for (const values of data) {
        const row = body.insertRow();
        for (const value of values) row.append(node('td', String(value)));
    }
    $(target).replaceChildren(grid);
}

let query;
let page = 0;
async function load(filters, nextPage) {
    show('Loading financial activity…');
    const params = new URLSearchParams(filters);
    params.set('page', nextPage);
    const data = await api(endpoint + '?' + params);
    const receipts = data.summary.filter(row => row.currency === 'CAD' && (row.kind === 'sale' || row.kind === 'refund'));
    $('receipts-panel').hidden = filters.has('kind') || !receipts.length;
    if (!$('receipts-panel').hidden) {
        const total = kind => receipts.filter(row => row.kind === kind)
            .reduce((sum, row) => sum + BigInt(row.amount_micros), 0n);
        const paid = total('sale');
        const refunds = total('refund');
        table('receipts', ['Amount paid', 'Refunds', 'Net received'], [[amount(paid, 'CAD'), amount(refunds, 'CAD'), amount(paid - refunds, 'CAD')]]);
    }
    table('summary', ['Activity', 'Service', 'Recorded amount', 'Recorded tax', 'Shipping charged', 'Unknown amounts'],
        data.summary.map(row => [labels[row.kind], labels[row.stream] ?? row.stream, amount(row.amount_micros, row.currency),
            row.tax_micros === null ? '—' : amount(row.tax_micros, row.currency),
            row.shipping_micros === null ? '—' : amount(row.shipping_micros, row.currency), row.unknown_count]));
    table('activity', ['Date (UTC)', 'Activity', 'Service', 'Amount', 'Date basis', 'Reference'],
        data.entries.map(row => [row.occurred_at.slice(0, 10), labels[row.kind], labels[row.stream] ?? row.stream,
            amount(row.amount_micros, row.currency), row.date_basis, row.reference]));
    query = filters;
    page = nextPage;
    $('previous').disabled = page === 0;
    $('next').disabled = !data.more;
    $('download').disabled = false;
    show('Page ' + (page + 1));
}

function selected() {
    return new URLSearchParams([...new FormData(form)].filter(([, value]) => value !== ''));
}

formAction(form, () => load(selected(), 0));
$('previous').addEventListener('click', () => load(query, page - 1).catch(error => show(error.message, true)));
$('next').addEventListener('click', () => load(query, page + 1).catch(error => show(error.message, true)));
async function downloadCsv(path, filename) {
    try {
        const response = await fetch(path, { cache: 'no-store' });
        if (!response.ok) throw new Error((await response.json()).error ?? 'Unable to export the report.');
        const url = URL.createObjectURL(await response.blob());
        const link = document.createElement('a');
        link.href = url;
        link.download = filename;
        link.click();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
    } catch (error) {
        show(error.message, true);
    }
}
$('download').addEventListener('click', () => downloadCsv(endpoint + '.csv?' + query, 'financial-activity.csv'));

const profitForm = $('profit-filters');
const profitEndpoint = endpoint + '/profitability';
profitForm.elements.start.value = form.elements.start.value;
profitForm.elements.end.value = today;
let profitQuery;
let profitPage = 0;
async function loadProfit(filters, page) {
    const params = new URLSearchParams(filters);
    params.set('page', page);
    const data = await api(profitEndpoint + '?' + params);
    const cents = value => value === null ? 'Unknown' : amount(BigInt(value) * 10000n, 'CAD');
    const margin = value => value === null ? 'Unknown' : value / 100 + '%';
    table('profit', ['Group', 'Orders', 'Incomplete', 'Missing estimates', 'Net revenue', 'Estimated contribution',
        'Actual contribution', 'Variance', 'Estimated margin', 'Actual margin', 'Supplier estimate', 'Supplier actual',
        'Supplier variance', 'Allocated AI'], data.entries.map(row => [
        labels[row.dimension] ?? row.dimension, row.orders, row.incomplete, row.missing_estimates,
        cents(row.revenue_cents), cents(row.estimated_cents), cents(row.actual_cents), cents(row.variance_cents),
        margin(row.estimated_margin_bps), margin(row.actual_margin_bps), cents(row.manufacturing_estimate_cents),
        cents(row.manufacturing_actual_cents), cents(row.manufacturing_variance_cents), cents(row.allocated_ai_cents)
    ]));
    table('unallocated', ['Currency', 'Charges', 'Unresolved', 'Reported cost', 'Converted cost'],
        data.unallocated.map(row => [row.currency ?? 'Unknown', row.charges, row.unresolved,
            amount(row.amount_micros, row.currency), cents(row.converted_cents)]));
    profitPage = page;
    profitQuery = filters;
    $('profit-previous').disabled = page === 0;
    $('profit-next').disabled = !data.more;
    $('profit-download').disabled = false;
    show('Profitability page ' + (page + 1));
}
formAction(profitForm, () => loadProfit(new URLSearchParams([...new FormData(profitForm)].filter(([, value]) => value)), 0));
for (const [id, offset] of [['profit-previous', -1], ['profit-next', 1]]) {
    $(id).onclick = () => loadProfit(profitQuery, profitPage + offset).catch(error => show(error.message, true));
}
$('profit-download').onclick = () => downloadCsv(profitEndpoint + '.csv?' + profitQuery, 'profitability.csv');

const agingForm = $('aging-filters');
const agingEndpoint = endpoint + '/aging';
let agingQuery;
let agingPage = 0;
async function loadAging(filters, page) {
    show('Loading aging balances…');
    const params = new URLSearchParams(filters);
    params.set('page', page);
    const data = await api(agingEndpoint + '?' + params);
    const sides = { customer: 'Customer receivables', partner: 'Partner payables' };
    const cents = value => amount(BigInt(value) * 10000n, 'CAD');
    table('aging-summary', ['Balance type', 'Days overdue', 'Records', 'Outstanding'],
        data.summary.map(row => [sides[row.side], row.bucket, row.count, cents(row.amount_cents)]));
    table('aging-accounts', ['Balance type', 'Account ID', 'Records', 'Outstanding', 'Overdue', 'Disputed'],
        data.accounts.map(row => [sides[row.side], row.account_id, row.count, cents(row.amount_cents),
            cents(row.overdue_cents), cents(row.disputed_cents)]));
    table('aging-detail', ['Balance type', 'Due date (UTC)', 'Date basis', 'Days overdue', 'Overdue', 'Outstanding', 'Status', 'Reference'],
        data.entries.map(row => [sides[row.side], row.due_on, row.due_basis, row.days_overdue, cents(row.overdue_cents),
            cents(row.amount_cents), row.disputed ? 'Disputed' : 'Open', row.reference]));
    data.entries.forEach((row, index) => {
        const details = node('details');
        details.append(node('summary', row.reference), node('p', 'Order ' + row.order_id),
            node('p', 'Original ' + cents(row.original_cents)));
        if (row.side === 'partner') {
            details.append(node('p', 'Payments ' + cents(row.payments_cents) + ' · Credit notes ' + cents(row.credits_cents)
                + ' · Applied credits ' + cents(row.applied_cents)));
        } else {
            details.append(node('p', [row.method, row.payable_status].filter(Boolean).join(' · ')));
        }
        for (const t of row.transactions) {
            details.append(node('p', [t.occurred_at, t.kind, t.reference, t.amount_cents === null ? '' : cents(t.amount_cents)].join(' · ')));
        }
        $('aging-detail').querySelector('tbody').rows[index].lastElementChild.replaceChildren(details);
    });
    agingQuery = filters;
    agingPage = page;
    $('aging-previous').disabled = page === 0;
    $('aging-next').disabled = !data.more;
    $('aging-download').disabled = false;
    show('Aging balances loaded. Page ' + (page + 1));
}
formAction(agingForm, () => loadAging(new URLSearchParams([...new FormData(agingForm)].filter(([, value]) => value !== '')), 0));
$('aging-previous').addEventListener('click', () => loadAging(agingQuery, agingPage - 1).catch(error => show(error.message, true)));
$('aging-next').addEventListener('click', () => loadAging(agingQuery, agingPage + 1).catch(error => show(error.message, true)));
$('aging-download').addEventListener('click', () => downloadCsv(agingEndpoint + '.csv?' + agingQuery, 'payment-aging.csv'));
load(selected(), 0).catch(error => show(error.message, true));
