import { $, api, button, formAction, link, money, node, show } from '/studio/ui.js';

const params = new URLSearchParams(location.search);
const version = params.get('version');
const listing = params.get('listing');
const form = $('license-review');
const panel = $('purchase-review');
const billing = $('billing');
const root = '/api/studio/digital/downloads';
let attempt;

async function saveDownload(line){
    const response=await fetch(root+'/lines/'+line,{method:'POST',cache:'no-store'});
    if(!response.ok)throw new Error((await response.json().catch(()=>({}))).error??'This download is unavailable.');
    const url=URL.createObjectURL(await response.blob());
    try{
        const anchor=link('Save model',url);
        anchor.download='model.glb';
        document.body.append(anchor);
        anchor.click();
        anchor.remove();
    }finally{
        setTimeout(()=>URL.revokeObjectURL(url),1000);
    }
    await loadDownloads();
}

async function loadDownloads(){
    const rows=await api(root);
    const container=$('downloads');
    container.replaceChildren();
    if(!rows.length){
        container.append(node('p','No licensed purchases yet.'));
        return;
    }
    for(const row of rows){
        const card=node('section');
        const paid=['paid','fulfilled'].includes(row.status);
        const available=paid&&!row.revoked&&new Date(row.expires_at)>new Date()&&row.downloads<row.max_downloads;
        card.append(node('h2',row.name),node('p',row.license+' license · '+row.downloads+' of '+row.max_downloads+' downloads used'));
        if(row.license_terms)card.append(node('p',row.license_terms));
        if(row.expires_at)card.append(node('p','Expires '+new Date(row.expires_at).toLocaleDateString()));
        if(available)card.append(button('Download licensed file',()=>saveDownload(row.order_line_id)));
        else card.append(node('p',row.revoked?'Access suspended':paid?'Download entitlement exhausted or expired':row.status.replaceAll('_',' ')));
        card.append(link('View order','/shop/?order='+row.id));
        container.append(card);
    }
}

async function load(){
    await loadDownloads();
    if(!version && !listing)return;
    const addresses=await api('/api/account/addresses');
    for(const a of addresses)billing.add(new Option([a.label,a.line1,a.province].join(', '),a.id));
    form.hidden=false;
    form.querySelector('button').disabled=!addresses.length;
    if(!addresses.length)show('Add a Canadian billing address before reviewing the license.');
}

form.addEventListener('change',()=>panel.replaceChildren());
formAction(form,async()=>{
    const choice={billing:billing.value,promo_code:$('promo-code').value.trim()};
    const endpoint=listing ? '/api/studio/digital/listings/'+encodeURIComponent(listing)
        : '/api/studio/versions/'+encodeURIComponent(version)+'/digital';
    panel.replaceChildren();
    const reviewed=await api(endpoint+'?'+new URLSearchParams(choice));
    if(choice.billing!==billing.value||choice.promo_code!==$('promo-code').value.trim())return;
    if(attempt?.quote_version!==reviewed.quote_version){
        attempt={...choice,key:crypto.randomUUID(),quote_version:reviewed.quote_version};
    }
    const input=attempt;
    const {quote}=reviewed;
    panel.replaceChildren(node('h2',quote.offer.title),
        node('p',quote.offer.license+' license · '+quote.offer.max_downloads+' downloads within '+quote.offer.entitlement_days+' days of payment'),
        node('p',quote.offer.license_terms),
        ...(quote.promotion?[node('p',quote.promotion.code+(quote.promotion.discount_cents?' ? '+money(quote.promotion.discount_cents)+' off':'')
            +(quote.promotion.credits?' ? '+quote.promotion.credits+' bonus credits':''))]:[]),
        node('p','Tax '+money(quote.tax_cents)),node('p','Total '+money(quote.total_cents)),
        button('Accept license and place order',async()=>{
            const placed=await api(endpoint,{method:'POST',body:input});
            location.assign('/shop/?order='+placed.id);
        }), button('Save license to cart',async()=>{
            const kind=listing?'public_digital':'private_digital';
            await api('/api/cart/offers/'+kind+'/'+encodeURIComponent(listing??version),{method:'PUT',body:{saved:true}});
            show('License saved to your cart.');
        }));
});
load().catch(error=>show(error.message,true));
