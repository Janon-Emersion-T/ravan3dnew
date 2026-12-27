import { $, api, formAction, input, money, node, show } from '/studio/ui.js';

const root='/api/admin/membership';
const tierForm=$('tier-form');
const assignment=$('assignment');
const chooser=$('tier');
const fields=[
    ['Tier name','name','text'],['Enable tier','enabled','checkbox'],['Qualification priority','priority','number'],
    ['Minimum lifetime paid spend (CAD cents, optional)','spend_floor_cents','number'],
    ['Catalog discount (basis points)','discount_basis_points','number'],['Monthly generation credits','monthly_credits','number'],
    ['Stripe recurring test price ID (optional)','stripe_price_id','text'],
    ['Subscription price (CAD cents, optional)','subscription_cents','number'],
    ['Billing interval','billing_interval','select'],
];
let tiers=[];
let draft;
function render(){
    draft=tiers.find(t=>t.id===chooser.value)??{
        id:crypto.randomUUID(),name:'',enabled:false,priority:0,spend_floor_cents:null,
        discount_basis_points:0,monthly_credits:0,stripe_price_id:null,subscription_cents:null,billing_interval:'month',
    };
    tierForm.replaceChildren();
    for(const [label,key,type] of fields){
        const [wrapper,control]=input(label,type,{name:key,required:!['enabled','spend_floor_cents','stripe_price_id','subscription_cents'].includes(key)});
        if(type==='select')control.append(new Option('Monthly','month'),new Option('Annual','year'));
        if(type==='checkbox')control.checked=draft[key];
        else control.value=draft[key]??'';
        if(type==='number'){control.min='0';control.step='1';}
        tierForm.append(wrapper);
    }
    tierForm.append(node('button','Save membership tier'));
}
async function load(){
    const existing=chooser.value;
    tiers=await api(root+'/tiers');
    chooser.replaceChildren(new Option('Add a tier',''),
        ...tiers.map(t=>new Option(t.name+(t.enabled?'':' (disabled)'),t.id)));
    chooser.value=existing;
    assignment.elements.tier_id.replaceChildren(new Option('Use spending qualification',''),
        ...tiers.filter(t=>t.enabled).map(t=>new Option(t.name,t.id)));
    render();
    $('membership-settings').hidden=false;
}
chooser.addEventListener('change',render);
formAction(tierForm,async()=>{
    const payload={id:draft.id};
    for(const [,key,type] of fields){
        const field=tierForm.elements[key];
        payload[key]=type==='checkbox'?field.checked:type==='number'
            ?(field.value===''?null:Number(field.value)):field.value.trim()||null;
    }
    await api(root+'/tiers',{method:'POST',body:payload});
    await load();
    chooser.value=payload.id;
    render();
    show('Membership tier saved.');
});
formAction(assignment,async()=>{
    await api(root+'/assignments',{method:'POST',body:{
        user_id:assignment.elements.user_id.value.trim(),
        tier_id:assignment.elements.tier_id.value||null,
    }});
    show('Membership assignment saved.');
});
formAction($('reconcile'),async form=>{
    const customer=form.elements.user_id.value.trim();
    await api(root+'/subscriptions/'+encodeURIComponent(customer)+'/reconcile',{
        method:'POST',body:{checkout_session:form.elements.checkout_session.value.trim()||null},
    });
    show('Subscription reconciled against Stripe.');
});
const invoices=$('subscription-invoices');
async function loadInvoices(path){
    const records=await api(path);
    invoices.replaceChildren();
    if(!records.length)invoices.append(node('p','No paid subscription invoices found.'));
    for(const record of records){
        const row=node('section');
        row.append(node('h3',record.invoice_id),
            node('p',new Date(record.starts_at).toLocaleDateString()+' ? '+money(record.paid_cents)
                +' paid ? '+money(record.refunded_cents)+' refunded'));
        if(record.refunds.length){
            const entries=node('ul');
            for(const refund of record.refunds)entries.append(node('li',money(refund.amount_cents)
                +' ? '+new Date(refund.at).toLocaleDateString()+' ? '+refund.id));
            row.append(entries);
        }
        if(record.paid_cents>0){
            const form=node('form');
            form.append(node('button','Reconcile Stripe refunds'));
            formAction(form,async()=>{
                await api(path+'/'+encodeURIComponent(record.invoice_id)+'/reconcile',{method:'POST',body:{}});
                await loadInvoices(path);
                show('Subscription refunds reconciled against Stripe.');
            });
            row.append(form);
        }
        invoices.append(row);
    }
}
formAction($('billing'),async form=>{
    invoices.replaceChildren();
    await loadInvoices(root+'/subscriptions/'+encodeURIComponent(form.elements.user_id.value.trim())+'/invoices');
});
load().catch(error=>show(error.message,true));
