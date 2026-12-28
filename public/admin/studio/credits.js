import { $, api, formAction, input, node } from '/studio/ui.js';

import { pricingFields } from '/admin/commerce/service-pricing.js';
const section=$('credit-sales');
const root='/api/admin/studio/credit-packages';
const provinces=['AB','BC','MB','NB','NL','NS','NT','NU','ON','PE','QC','SK','YT'];
const status=$('credit-sales-status');

function editor(container,items,names,defaults,fields,endpoint){
    const choose=node('select');
    for(const [index,item] of items.entries())choose.add(new Option(names(item),String(index)));
    choose.add(new Option('Add new','new'));
    choose.setAttribute('aria-label',fields[0][0]);
    const form=node('form');
    let pricing;
    function render(){
        const data=choose.value==='new'?defaults():items[Number(choose.value)];
        form.dataset.id=data.id ?? '';
        form.replaceChildren();
        for(const [name,key,type,required] of fields){
            const [label,field]=input(name,type,{name:key,required});
            if(type==='select')for(const province of provinces)field.add(new Option(province,province));
            if(type==='checkbox')field.checked=Boolean(data[key]);
            else field.value=data[key] ?? '';
            if(type==='number'){field.min='0';field.step='1';}
            form.append(label);
        }
        form.append(node('button','Save'));
        if(endpoint===root)pricing=pricingFields(form);
    }
    const updating=()=>render();
    choose.addEventListener('change',updating);
    render();
    container.replaceChildren(choose,form);
    formAction(form,async()=>{
        const body={};
        if(form.dataset.id)body.id=form.dataset.id;
        for(const [,key,type] of fields){
            const field=form.elements[key];
            body[key]=type==='checkbox'?field.checked:type==='number'
                ?(field.value===''?null:Number(field.value)):(field.value||null);
        }
        if(pricing)body.pricing=pricing();
        await api(endpoint,{method:'POST',body});
        if(endpoint.startsWith('/api/admin/studio/design-taxes')){
            await loadDesignTaxes();
            $('design-tax-status').textContent='Saved.';
        }else{
            await load();
            status.textContent='Saved.';
        }
    });
}

async function load(){
    try{
        const config=await api(root);
        editor($('credit-packages'),config.packages,item=>item.name+(item.enabled?'':' (disabled)'),
            ()=>({id:crypto.randomUUID(),credits:1,price_cents:50,enabled:false}),[
                ['Package name','name','text',true],['Credits','credits','number',true],
                ['Price in CAD cents','price_cents','number',true],['Expiration in days (optional)','expires_days','number',false],
                ['Eligible customer account UUID (optional)','customer_id','text',false],
                ['Offer this package','enabled','checkbox',false]
            ],root);
        editor($('credit-taxes'),config.tax_rules,item=>item.province,()=>({province:'ON',basis_points:0}),[
            ['Billing province or territory','province','select',true],['Reviewed tax rate in basis points','basis_points','number',true]
        ],root+'/tax');
    }catch(error){status.textContent=error.message;}
}
section.addEventListener('toggle',()=>{if(section.open)load();});
const designTax=$('design-tax-settings');
async function loadDesignTaxes(){
    const endpoint='/api/admin/studio/design-taxes';
    try{
        for(const [holder,path] of [['design-taxes',endpoint],['digital-taxes',endpoint+'?scope=digital']]){
            const rules=await api(path);
            editor($(holder),rules,item=>item.province,()=>({province:'ON',basis_points:0}),[
                ['Billing province or territory','province','select',true],
                ['Reviewed tax rate (basis points)','basis_points','number',true]
            ],path);
        }
    }catch(error){$('design-tax-status').textContent=error.message;}
}
designTax.addEventListener('toggle',()=>{if(designTax.open)loadDesignTaxes();});

const generationForm=$('generation-price-form');
const generationStatus=$('generation-price-status');
const generationRoot='/api/admin/studio/generation-prices';
const generationSection=$('generation-pricing');

async function generationPrices(){
    const user=generationForm.elements.user_id.value.trim();
    const selected=generationForm.elements.operation.value;
    try{
        const result=await api(generationRoot+(user?'?'+new URLSearchParams({user}):''));
        generationForm.elements.credit_units.value=result[selected]??'';
        generationStatus.textContent='Prices loaded.';
    }catch(error){generationStatus.textContent=error.message;}
}
$('generation-price-load').addEventListener('click',generationPrices);
generationSection.addEventListener('toggle',()=>{if(generationSection.open)generationPrices();});
generationForm.elements.operation.addEventListener('change',generationPrices);
formAction(generationForm,async()=>{
    const fields=generationForm.elements;
    try{
        await api(generationRoot,{method:'POST',body:{user_id:fields.user_id.value.trim()||null,operation:fields.operation.value,
            credit_units:fields.credit_units.value?Number(fields.credit_units.value):null}});
        generationStatus.textContent='Credit price saved.';
    }catch(error){generationStatus.textContent=error.message;}
});
