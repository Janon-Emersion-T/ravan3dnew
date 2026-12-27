import { $, api, button, formAction, link, money, node, show } from '/studio/ui.js';

const quote = new URLSearchParams(location.search).get('quote');
const form = $('design-payment');
const panel = $('payment-review');
const billing = $('billing');
const root = '/api/studio/quotes/' + encodeURIComponent(quote ?? '') + '/design';
let attempt;

async function load(){
    if(!quote){show('Open an accepted professional design quote from your Studio project.');return;}
    const addresses=await api('/api/account/addresses');
    billing.add(new Option('Reuse the address on a paid deposit',''));
    for(const entry of addresses){
        billing.add(new Option([entry.label,entry.line1,entry.city,entry.province].join(', '),entry.id));
    }
    if(addresses.length)billing.selectedIndex=1;
    form.hidden=false;
}

form.addEventListener('change',()=>panel.replaceChildren());
formAction(form,async()=>{
    panel.replaceChildren();
    const address=billing.value;
    const response=await api(root+(address?'?'+new URLSearchParams({billing:address}):''));
    if(address!==billing.value)return;
    if(response.order_id){
        panel.append(link('View existing design order','/shop/?order='+response.order_id));
        return;
    }
    const {terms,quote_version}=response;
    if(attempt?.quote_version!==quote_version){
        attempt={key:crypto.randomUUID(),quote_version,billing:address||null};
    }
    const order=attempt;
    panel.replaceChildren(node('h2',terms.title),node('p',terms.stage==='full'?'Design fee':terms.stage==='deposit'?'Design deposit':'Design balance'),
        node('p','Subtotal '+money(terms.subtotal_cents)),node('p','Tax '+money(terms.tax_cents)),
        node('p','Total '+money(terms.total_cents)),button('Place design order',async()=>{
            const result=await api(root,{method:'POST',body:order});
            location.assign('/shop/?order='+result.id);
        }));
});
load().catch(error=>show(error.message,true));
