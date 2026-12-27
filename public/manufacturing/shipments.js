import { api, button, formAction, input, link, node, show } from '/studio/ui.js';

export function shipments(base, staff, refreshAssignment) {
    const details=node('details');
    const body=node('div');
    details.append(node('summary','Shipments'),body);

    async function load(){
        const data=await api(base);
        body.replaceChildren();
        if(data.address){
            const a=data.address;
            body.append(node('p',[a.recipient,a.line1,a.line2,a.city,a.province,a.postal_code].filter(Boolean).join(', ')));
        }
        if(!data.shipments.length)body.append(node('p','No packages have been dispatched.'));
        for(const parcel of data.shipments){
            const section=node('section');
            section.append(node('p',parcel.quantity+' item(s) · '+parcel.carrier+' · '+parcel.tracking_number));
            section.append(node('p',parcel.delivered_at?'Delivered':'Dispatched'));
            if(parcel.tracking_url)section.append(link('Track package',parcel.tracking_url));
            if(staff&&!parcel.delivered_at)section.append(button('Confirm delivery',async()=>{
                await api(base+'/'+parcel.id+'/delivered',{method:'POST'});
                await refreshAssignment();
                show('Package delivery recorded.');
            }));
            body.append(section);
        }
        const remaining=data.quantity-data.shipments.reduce((total,parcel)=>total+parcel.quantity,0);
        if(!data.can_dispatch||remaining<=0)return;
        const form=node('form');
        const [count,quantity]=input('Quantity in package','number',{required:true,min:1,max:remaining,step:1,value:remaining});
        const [courier,carrier]=input('Carrier','text',{required:true,maxLength:100});
        const [code,tracking]=input('Tracking number','text',{required:true,maxLength:140});
        const [address,url]=input('Tracking URL (optional)','url',{maxLength:800});
        form.append(count,courier,code,address,node('button','Record dispatch'));
        let id=crypto.randomUUID();
        form.addEventListener('input',()=>{id=crypto.randomUUID();});
        formAction(form,async()=>{
            await api(base,{method:'POST',body:{id,quantity:Number(quantity.value),carrier:carrier.value,
                tracking_number:tracking.value,tracking_url:url.value||null}});
            await refreshAssignment();
            show('Package dispatch recorded.');
        });
        body.append(form);
    }

    details.addEventListener('toggle',()=>{
        if(details.open)load().catch(error=>body.replaceChildren(node('p',error.message),button('Try again',load)));
    });
    return details;
}
