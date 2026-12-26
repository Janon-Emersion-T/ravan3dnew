import * as THREE from 'three';
import { GLTFLoader } from '/assets/vendor/three/addons/loaders/GLTFLoader.js';
import { OrbitControls } from '/assets/vendor/three/addons/controls/OrbitControls.js';

function release(model) {
    const resources = new Set();
    model.traverse(object => {
        if (object.geometry) resources.add(object.geometry);
        for (const material of [object.material].flat().filter(Boolean)) {
            resources.add(material);
            for (const property of Object.values(material)) {
                if (property?.isTexture) resources.add(property);
            }
        }
    });
    for (const resource of resources) resource.dispose();
}

export async function mount(container, url, signal) {
    const response = await fetch(url, { signal });
    if (!response.ok) throw new Error('Model preview is unavailable.');
    const model = (await new GLTFLoader().parseAsync(await response.arrayBuffer(), '')).scene;
    let renderer;
    try {
        signal.throwIfAborted();
        renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true });
        const box = new THREE.Box3().setFromObject(model);
        const span = box.getSize(new THREE.Vector3());
        const max = Math.max(span.x, span.y, span.z);
        if (!Number.isFinite(max) || max <= 0) throw new Error('This model has no visible geometry.');
        const centered = new THREE.Group();
        model.position.sub(box.getCenter(new THREE.Vector3()));
        centered.add(model);
        const framed = new THREE.Group();
        framed.scale.setScalar(1 / max);
        framed.add(centered);
        const scene = new THREE.Scene();
        scene.add(framed, new THREE.HemisphereLight(0xffffff, 0x64748b, 2.2));
        const key = new THREE.DirectionalLight(0xffffff, 2);
        key.position.set(3, 5, 4);
        scene.add(key);
        const camera = new THREE.PerspectiveCamera(42, 1, 0.01, 300);
        camera.position.set(2.2, 1.5, 2.3);
        renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
        const canvas = renderer.domElement;
        canvas.tabIndex = 0;
        canvas.setAttribute('aria-label', '3D product preview. Use arrow keys to move the view.');
        container.replaceChildren(canvas);
        const controls = new OrbitControls(camera, canvas);
        controls.enableDamping = false;
        controls.listenToKeyEvents(canvas);
        controls.update();
        controls.saveState();

        const draw = () => renderer.render(scene, camera);
        const size = () => {
            const width = Math.max(1, container.clientWidth);
            const height = Math.max(1, container.clientHeight);
            camera.aspect = width / height;
            camera.updateProjectionMatrix();
            renderer.setSize(width, height, false);
            draw();
        };
        size();
        const observer = new ResizeObserver(size);
        observer.observe(container);
        controls.addEventListener('change', draw);

        function dispose() {
            observer.disconnect();
            controls.dispose();
            release(model);
            renderer.dispose();
            canvas.remove();
        }
        signal.addEventListener('abort', dispose, { once: true });
        return {
            scale(height, width, depth) {
                centered.scale.set(width, height, depth);
                if (Math.max(height, width, depth) > 1.75) {
                    camera.position.copy(camera.position.normalize().multiplyScalar(Math.max(height, width, depth) * 2.5));
                    controls.update();
                }
                draw();
            },
            reset() { controls.reset(); draw(); },
        };
    } catch (error) {
        release(model);
        renderer?.dispose();
        throw error;
    }
}
