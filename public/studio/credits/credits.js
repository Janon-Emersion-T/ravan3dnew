import { $, api, button, formAction, money, node, show } from '/studio/ui.js';

const root='/api/studio/credit-packages';
const form=$('credit-review');
const panel=$('payment-review');
let attempt;

async function load(){
    const packages=await api(root);
    if(!packages.length){
        show('No generation credit packages are available.');
        return;
    }
    const addresses=await api('/api/account/addresses');
    if(!addresses.length)show('Add a Canadian billing address before purchasing credits.');
    $('package').replaceChildren(...packages.map(p=>new Option(
        p.name+' · '+p.credits+' credits · '+money(p.price_cents),p.id
    )));
    $('billing').replaceChildren(...addresses.map(a=>new Option([a.label,a.line1,a.city,a.province].join(', '),a.id)));
    form.hidden=false;
    form.querySelector('button').disabled=!addresses.length;
}

form.addEventListener('change',()=>panel.replaceChildren());
formAction(form,async()=>{
    const choice={package:$('package').value,billing:$('billing').value,promo_code:$('promo-code').value.trim()};
    panel.replaceChildren();
    const reviewed=await api(root+'/quote?'+new URLSearchParams(choice));
    if($('package').value!==choice.package||$('billing').value!==choice.billing||$('promo-code').value.trim()!==choice.promo_code)return;
    const q=reviewed.quote;
    if(attempt?.quote_version!==reviewed.quote_version){
        attempt={...choice,key:crypto.randomUUID(),quote_version:reviewed.quote_version};
    }
    const order=attempt;
    panel.replaceChildren(node('h2',q.package.name),node('p',q.package.credits+' generation credits'),
        node('p',q.package.expires_days ? 'Expires '+q.package.expires_days+' days after payment.' : 'Credits have no expiration.'),
        ...(q.promotion?[node('p',q.promotion.code+(q.promotion.discount_cents?' ? '+money(q.promotion.discount_cents)+' off':'')
            +(q.promotion.credits?' ? '+q.promotion.credits+' bonus credits':''))]:[]),
        node('p','Tax '+money(q.tax_cents)),node('p','Total '+money(q.total_cents)),
        node('p',q.total_cents===0?'Credits become available when you place this order.':'Credits become available after payment is confirmed.'),
        button('Place credit order',async()=>{
            const result=await api(root+'/quote',{method:'POST',body:order});
            location.assign('/shop/?order='+result.id);
        }));
});
load().catch(error=>show(error.message,true));
