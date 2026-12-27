import { $, api, formAction, input, node, show } from '/studio/ui.js';

const endpoint='/api/admin/promotions';
const form=$('rule-form');
const select=$('rule');
const types=[['Percentage off','percent'],['Fixed amount off','fixed'],['Free delivery','free_shipping'],['Bonus Studio credits','credits']];
const fields=[
    ['Code','code','text',true],['Enabled','enabled','checkbox'],['Offer type','kind','select',true],
    ['Amount (basis points, CAD cents, credits, or zero for free delivery)','amount','number',true],
    ['Stack with membership discounts','membership_stack','checkbox'],
    ['Customer UUID (optional)','customer_id','text'],['Membership tier UUID (optional)','tier_id','text'],
    ['Catalog product UUID (optional)','product_id','text'],
    ['Starts at (local time, optional)','starts_at','datetime-local'],
    ['Expires at (local time, optional)','ends_at','datetime-local'],
    ['Total redemption limit (optional)','max_uses','number'],['Limit per customer','max_per_customer','number',true],
];
let rules=[];
let draft;

function render(){
    draft=rules.find(row=>row.id===select.value)??{
        id:crypto.randomUUID(),kind:'percent',amount:1000,max_per_customer:1,enabled:false,membership_stack:false,
    };
    form.replaceChildren();
    for(const [label,key,type,required] of fields){
        const [wrapper,control]=input(label,type,{name:key,required:Boolean(required)});
        if(type==='select')control.replaceChildren(...types.map(([name,value])=>new Option(name,value)));
        if(type==='checkbox')control.checked=Boolean(draft[key]);
        else if(type==='datetime-local'&&draft[key]){
            const date=new Date(draft[key]);
            control.value=new Date(date.getTime()-date.getTimezoneOffset()*60000).toISOString().slice(0,16);
        }else control.value=draft[key]??'';
        if(type==='number'){control.min=key==='amount'?'0':'1';control.step='1';}
        form.append(wrapper);
    }
    form.append(node('button','Save promotion'));
}

async function load(selected=''){
    rules=await api(endpoint);
    select.replaceChildren(new Option('New promotion',''),...rules.map(row=>new Option(row.code+(row.enabled?'':' (disabled)'),row.id)));
    select.value=selected;
    render();
    $('promotion-settings').hidden=false;
}

select.addEventListener('change',render);
formAction(form,async()=>{
    const payload={id:draft.id};
    for(const [,key,type] of fields){
        const control=form.elements[key];
        if(type==='checkbox')payload[key]=control.checked;
        else if(!control.value.trim())payload[key]=null;
        else if(type==='number')payload[key]=Number(control.value);
        else if(type==='datetime-local')payload[key]=new Date(control.value).toISOString();
        else payload[key]=control.value.trim();
    }
    await api(endpoint,{method:'POST',body:payload});
    await load(payload.id);
    show('Promotion saved.');
});
load().catch(error=>show(error.message,true));
