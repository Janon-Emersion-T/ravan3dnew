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

const views = {
    front:[0,0,1], back:[0,0,-1], left:[-1,0,0], right:[1,0,0],
    top:[0,1,.0001], bottom:[0,-1,.0001],
};

export async function mount(container, url, signal) {
    const response = await fetch(url, { signal });
    if (!response.ok) throw new Error('Model preview is unavailable.');
    const model = (await new GLTFLoader().parseAsync(await response.arrayBuffer(), '')).scene;
    let renderer, controls, observer, grid, plate, bounds;
    try {
        signal.throwIfAborted();
        renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true });
        const box = new THREE.Box3().setFromObject(model);
        const span = box.getSize(new THREE.Vector3());
        const max = Math.max(span.x, span.y, span.z);
        if (!Number.isFinite(max) || max <= 0) throw new Error('This model has no visible geometry.');
        const centered = new THREE.Group();
        const modelCenter = box.getCenter(new THREE.Vector3());
        model.position.sub(modelCenter);
        centered.add(model);
        const framed = new THREE.Group();
        framed.scale.setScalar(1 / max);
        framed.add(centered);
        const scene = new THREE.Scene();
        scene.add(framed, new THREE.HemisphereLight(0xffffff, 0x64748b, 2.2));
        const key = new THREE.DirectionalLight(0xffffff, 2);
        key.position.set(3, 5, 4);
        scene.add(key);
        grid = new THREE.GridHelper(3, 12, 0x526477, 0xa3b0bd);
        grid.position.y = -span.y / (2 * max);
        grid.visible = false;
        plate = new THREE.GridHelper(1, 10, 0x116cab, 0x84aac9);
        plate.position.y = grid.position.y - 0.002;
        plate.visible = false;
        bounds = new THREE.BoxHelper(framed, 0x1379b3);
        bounds.visible = false;
        scene.add(grid, plate, bounds);

        const perspective = new THREE.PerspectiveCamera(42, 1, 0.01, 300);
        const ortho = new THREE.OrthographicCamera(-1, 1, 1, -1, 0.01, 300);
        const initial = new THREE.Vector3(2.2, 1.5, 2.3);
        let camera = perspective;
        camera.position.copy(initial);
        renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
        const canvas = renderer.domElement;
        canvas.tabIndex = 0;
        canvas.setAttribute('aria-label', '3D model. Drag to rotate and use arrow keys to pan.');
        container.replaceChildren(canvas);
        controls = new OrbitControls(camera, canvas);
        controls.listenToKeyEvents(canvas);
        controls.update();

        const draw = () => renderer.render(scene, camera);
        const size = () => {
            const width = Math.max(1, container.clientWidth);
            const height = Math.max(1, container.clientHeight);
            const aspect = width / height;
            perspective.aspect = aspect;
            perspective.updateProjectionMatrix();
            ortho.left = -1.25 * aspect;
            ortho.right = 1.25 * aspect;
            ortho.top = 1.25;
            ortho.bottom = -1.25;
            ortho.updateProjectionMatrix();
            renderer.setSize(width, height, false);
            draw();
        };
        size();
        observer = new ResizeObserver(size);
        observer.observe(container);
        controls.addEventListener('change', draw);

        const originalMaterials = new Map();
        let wireframe = false;
        model.traverse(object => {
            for (const mat of [object.material].flat().filter(Boolean)) {
                if (mat.color && !originalMaterials.has(mat)) {
                    originalMaterials.set(mat, [mat.color.clone(), mat.roughness, mat.metalness, mat.wireframe]);
                }
            }
        });
        function dispose() {
            observer.disconnect();
            controls.dispose();
            release(model);
            grid.dispose();
            plate.dispose();
            bounds.geometry.dispose();
            bounds.material.dispose();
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
                grid.position.y = -height * span.y / (2 * max);
                plate.position.y = grid.position.y - 0.002;
                bounds.update();
                draw();
            },
            direction(view) {
                const vector = views[view];
                if (!vector) return;
                const distance = Math.max(2.5, camera.position.distanceTo(controls.target));
                controls.target.set(0,0,0);
                camera.position.set(...vector).normalize().multiplyScalar(distance);
                controls.update();
                draw();
            },
            projection(orthographic = camera === perspective) {
                const next = orthographic ? ortho : perspective;
                next.position.copy(camera.position);
                next.lookAt(controls.target);
                camera = next;
                controls.object = next;
                controls.update();
                size();
                return orthographic;
            },
            pickSurface(onPick) {
                let start;
                const ray = new THREE.Raycaster();
                canvas.addEventListener('pointerdown', event => {
                    if (event.isPrimary && event.button === 0) start = [event.clientX, event.clientY];
                }, { signal });
                canvas.addEventListener('pointercancel', () => { start = undefined; }, { signal });
                canvas.addEventListener('pointerup', event => {
                    if (!event.isPrimary || !start) return;
                    const distance = Math.hypot(event.clientX - start[0], event.clientY - start[1]);
                    start = undefined;
                    if (distance > 5) return;
                    const rect = canvas.getBoundingClientRect();
                    ray.setFromCamera(new THREE.Vector2(
                        2 * (event.clientX - rect.left) / rect.width - 1,
                        1 - 2 * (event.clientY - rect.top) / rect.height,
                    ), camera);
                    const hit = ray.intersectObject(model, true).find(item => item.face);
                    if (!hit) return;
                    const point = centered.worldToLocal(hit.point).add(modelCenter);
                    const relative = new THREE.Matrix4().copy(centered.matrixWorld).invert().multiply(hit.object.matrixWorld);
                    const normal = hit.face.normal.clone().applyNormalMatrix(new THREE.Matrix3().getNormalMatrix(relative));
                    onPick(point.toArray(), normal.toArray());
                }, { signal });
            },
            grid(visible = !grid.visible) { grid.visible = visible; draw(); return visible; },
            measurements(visible = !bounds.visible) { bounds.visible = visible; draw(); return visible; },
            buildPlate(widthMm, depthMm, visible) {
                plate.scale.set(widthMm / max, 1, depthMm / max);
                plate.visible = visible;
                draw();
            },
            wireframe(visible = !wireframe) {
                wireframe = visible;
                for (const [material, initial] of originalMaterials) {
                    if (typeof initial[3] === 'boolean') {
                        material.wireframe = wireframe || initial[3];
                        material.needsUpdate = true;
                    }
                }
                draw();
                return wireframe;
            },
            appearance(color, finish) {
                const valid = color && CSS.supports('color', color);
                for (const [mat,[initialColor,roughness,metalness]] of originalMaterials) {
                    if (valid) mat.color.setStyle(color);
                    else mat.color.copy(initialColor);
                    if (roughness !== undefined) mat.roughness = finish === 'matte' ? .9 : finish === 'gloss' ? .22 : roughness;
                    if (metalness !== undefined) mat.metalness = finish === 'metal' ? .75 : metalness;
                }
                draw();
            },
            reset() {
                controls.target.set(0,0,0);
                camera.position.copy(initial);
                camera.zoom = 1;
                camera.updateProjectionMatrix();
                controls.update();
                draw();
            },
        };
    } catch (error) {
        observer?.disconnect();
        controls?.dispose();
        grid?.dispose();
        plate?.dispose();
        bounds?.geometry.dispose();
        bounds?.material.dispose();
        release(model);
        renderer?.dispose();
        renderer?.domElement.remove();
        throw error;
    }
}
