import { $, api, formAction, input, node } from '/studio/ui.js';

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
        await api(endpoint,{method:'POST',body});
        await load();
        status.textContent='Saved.';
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
