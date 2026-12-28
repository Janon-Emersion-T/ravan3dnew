import { $, api, button, formAction, link, node, show } from '/studio/ui.js';

export async function loadNotices(container, endpoint) {
    const notices=await api(endpoint);
    container.replaceChildren();
    if(!notices.length){
        container.append(node('p','No notifications yet.'));
        return;
    }
    const list=node('ul');
    for(const notice of notices){
        const entry=node('li');
        entry.append(node('p',notice.body),node('p',new Date(notice.created_at).toLocaleString()));
        if(notice.order_id)entry.append(link('View order','/shop/?order='+encodeURIComponent(notice.order_id)));
        if(notice.project_id)entry.append(link('View Studio project','/studio/?project='+encodeURIComponent(notice.project_id)));
        if(!notice.read_at)entry.append(button('Mark as read',async()=>{
            await api(endpoint+'/'+notice.id+'/read',{method:'POST'});
            await loadNotices(container,endpoint);
        }));
        list.append(entry);
    }
    container.append(list);
}

const form=$('notification-preferences');
if(form){
    const resource='/api/account/notification-preferences';
    async function init(){
        const prefs=await api(resource);
        form.elements.order_email.checked=prefs.order_email;
        form.elements.partner_email.checked=prefs.partner_email;
        form.hidden=false;
        await loadNotices($('notification-list'),'/api/account/notifications');
    }
    formAction(form,async()=>{
        await api(resource,{method:'POST',body:{order_email:form.elements.order_email.checked,
            partner_email:form.elements.partner_email.checked}});
        show('Email preferences saved.');
    });
    init().catch(error=>show(error.message,true));
}
