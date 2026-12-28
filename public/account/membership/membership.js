import { $, api, button, input, link, money, node, show } from '/studio/ui.js';

const endpoint='/api/account/membership/subscription';
const sources={manual:'Assigned by Ravan3D',spending:'Qualified by paid orders',subscription:'Paid subscription'};

async function load(){
    const [membership,billing]=await Promise.all([api('/api/account/membership'),api(endpoint)]);
    renderInvoices(billing);
    $('benefits').replaceChildren();
    if(membership){
        $('benefits').append(node('h2',membership.name),node('p',sources[membership.source]),
            node('p',(membership.discount_basis_points/100).toLocaleString()+'% off eligible catalog items'),
            node('p',membership.monthly_credits+' Studio credits per calendar month'),
            link('View Studio credit balance','/studio/'));
    }else $('benefits').append(node('p','Your account has no active membership tier.'));
    const plans=$('plans');
    plans.replaceChildren();
    $('subscription').hidden=!billing.subscription&&(!billing.checkout_available||billing.plans.length===0);
    const active=billing.subscription;
    if(active?.confirmed){
        plans.append(node('h3',active.tier));
        if(active.payment_failed)plans.append(node('p','Stripe could not collect the latest renewal. Benefits expire at the end of the paid period.'));
        if(active.change){
            const messages={submitting:'Confirm the pending request to recover its Stripe invoice.',
                pending:'Waiting for Stripe to confirm the plan-change invoice.',
                payment_failed:'Stripe could not collect the plan-change invoice. Your previous plan stays active.'};
            plans.append(node('p',messages[active.change.status]));
            if(active.change.status==='submitting'&&billing.checkout_available){
                plans.append(button('Resume plan change',()=>confirmChange(active.change.id)));
            }
        }
        if(active.paid_through)plans.append(node('p','Paid through '+new Date(active.paid_through).toLocaleDateString('en-CA',{timeZone:'UTC'})));
        if(active.payment_failed||active.change?.status==='payment_failed'){
            plans.append(button('Open Stripe test invoice',async()=>{
                const result=await api('/api/account/membership/pay-invoice',{method:'POST'});
                location.assign(result.url);
            }));
        }
        if(active.cancel_at_period_end)plans.append(node('p','Cancellation is scheduled for the end of the billing period.'));
        plans.append(button(active.cancel_at_period_end?'Resume renewal':'Cancel at end of billing period',async()=>{
            await api(endpoint,{method:'POST',body:{cancel_at_period_end:!active.cancel_at_period_end}});
            await load();
        }));
        if(billing.checkout_available&&!active.change&&!active.cancel_at_period_end){
            for(const plan of billing.plans.filter(plan=>plan.id!==active.id)){
                plans.append(button('Review '+plan.name+' · '+planCost(plan),()=>previewChange(plan,plans)));
            }
        }
    }else{
        const available=active?[{id:active.id,name:active.tier}]:billing.plans;
        for(const plan of available){
            const title=plan.subscription_cents===undefined?plan.name:plan.name+' · '+planCost(plan);
            plans.append(node('h3',title));
            if(billing.checkout_available){
                const [label,code]=input('Membership promotion codes, separated by commas (optional)','text',{
                    maxLength:168,autocomplete:'off',
                });
                if(!active)plans.append(label);
                plans.append(button(active?'Review pending checkout':'Review subscription checkout',
                    ()=>reviewPurchase(plan,plans,code.value.trim())));
            }
        }
    }
}

function renderInvoices({ invoices, invoice_downloads_available: downloadable }) {
    const format = new Intl.DateTimeFormat('en-CA', { timeZone: 'UTC', dateStyle: 'medium' });
    $('billing-history').hidden = invoices.length === 0;
    $('invoice-availability').textContent = downloadable || !invoices.length ? '' : 'Stripe test invoice downloads are unavailable.';
    $('membership-invoices').replaceChildren(...invoices.map(invoice => {
        const period = format.formatRange(new Date(invoice.starts_at), new Date(invoice.ends_at));
        const row = node('li');
        row.append(node('p', period + ' · Paid ' + money(invoice.paid_cents)));
        if (invoice.refunded_cents) row.append(node('p', 'Refunded ' + money(invoice.refunded_cents)));
        if (downloadable) {
            row.append(button('Download subscription invoice PDF', async () => {
                const path = '/api/account/membership/invoices/' + encodeURIComponent(invoice.invoice_id) + '/pdf';
                const { url } = await api(path, { method: 'POST' });
                location.assign(url);
            }));
        }
        return row;
    }));
}
async function reviewPurchase(plan,plans,code){
    const path=endpoint+'/'+encodeURIComponent(plan.id);
    const query=code?'?'+new URLSearchParams({promo_code:code}):'';
    const quote=await api(path+query);
    $('purchase-preview')?.remove();
    const review=node('section');
    review.id='purchase-preview';
    review.append(node('h3','Review '+plan.name),
        node('p','First invoice before tax '+money(quote.first_subtotal_cents)),
        node('p','Recurring price '+money(quote.recurring_cents)+' per '+quote.billing_interval));
    if(quote.promotion_codes)review.append(node('p','Promotion codes '+quote.promotion_codes));
    if(quote.bonus_credits>0)review.append(node('p',quote.bonus_credits+' bonus Studio credits after the first invoice is paid'));
    review.append(button('Continue to Stripe checkout',async()=>{
        const result=await api(path,{method:'POST',body:{
            promo_code:code||null,promotion_version:quote.promotion_version,
        }});
        if(result.url)location.assign(result.url);
        else await load();
    }));
    plans.append(review);
}

function planCost(plan){
    return money(plan.subscription_cents)+' per '+plan.billing_interval;
}

async function confirmChange(id){
    await api('/api/account/membership/plan-change/'+id,{method:'POST'});
    await load();
}

async function previewChange(plan,plans){
    const quote=await api('/api/account/membership/plan-preview/'+plan.id,{method:'POST'});
    $('plan-preview')?.remove();
    const review=node('div');
    review.id='plan-preview';
    review.append(node('h3','Review '+plan.name),
        node('p','Recurring price '+planCost(plan)),
        node('p','Proration before tax '+money(quote.proration_cents)),
        node('p','Estimated amount due on the next invoice '+money(quote.next_invoice_due_cents)),
        button('Confirm plan change',()=>confirmChange(quote.id)));
    plans.append(review);
}

load().catch(error=>show(error.message,true));
