import { $, api, button, link, money, node, show } from '/studio/ui.js';

const endpoint='/api/account/membership/subscription';
const sources={manual:'Assigned by Ravan3D',spending:'Qualified by paid orders',subscription:'Paid subscription'};

async function load(){
    const [membership,billing]=await Promise.all([api('/api/account/membership'),api(endpoint)]);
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
        if(active.paid_through)plans.append(node('p','Paid through '+new Date(active.paid_through).toLocaleDateString('en-CA',{timeZone:'UTC'})));
        if(active.cancel_at_period_end)plans.append(node('p','Cancellation is scheduled for the end of the billing period.'));
        plans.append(button(active.cancel_at_period_end?'Resume renewal':'Cancel at end of billing period',async()=>{
            await api(endpoint,{method:'POST',body:{cancel_at_period_end:!active.cancel_at_period_end}});
            await load();
        }));
    }else{
        const available=active?[{id:active.id,name:active.tier}]:billing.plans;
        for(const plan of available){
            const title=plan.subscription_cents===undefined?plan.name:plan.name+' · '+money(plan.subscription_cents)+' per month';
            plans.append(node('h3',title));
            if(billing.checkout_available)plans.append(button(active?'Resume Checkout':'Subscribe in Stripe test mode',async()=>{
                const result=await api(endpoint+'/'+plan.id,{method:'POST'});
                if(result.url)location.assign(result.url);
                else await load();
            }));
        }
    }
}
load().catch(error=>show(error.message,true));
