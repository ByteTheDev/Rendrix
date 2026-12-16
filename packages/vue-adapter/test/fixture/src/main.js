import {
  createApp, defineComponent, ref, computed, watch, onMounted, onUnmounted, h,
} from '../../../src/index.js';

globalThis.log = [];

const Child = defineComponent({
  name: 'Child',
  props: { n: { type: Number, default: 0 } },
  setup(props) {
    onMounted(() => log.push('child-mounted:' + props.n));
    onUnmounted(() => log.push('child-unmounted'));
    watch(() => props.n, (value) => log.push('child-n:' + value));
    return () =>
      h('span', {
        id: 'child',
        class: props.n % 2 === 1 ? 'odd' : 'even',
        style: { color: props.n % 2 === 1 ? 'red' : 'blue' },
      }, 'c=' + props.n);
  },
});

const App = defineComponent({
  name: 'App',
  setup() {
    const n = ref(0);
    const items = ref(['a', 'b']);
    const show = ref(true);
    const draft = ref('');
    const doubled = computed(() => n.value * 2);

    onMounted(() => log.push('mounted'));
    onUnmounted(() => log.push('unmounted'));

    globalThis.setN = (value) => { n.value = value; };
    globalThis.setShow = (value) => { show.value = value; };
    globalThis.setItems = (value) => { items.value = value; };

    return () =>
      h('div', { id: 'app' },
        h('button', { id: 'b', onClick: () => { n.value++; } }, 'n=' + n.value + '/' + doubled.value),
        show.value
          ? h(Child, { n: n.value })
          : h('i', { id: 'fb' }, 'hidden'),
        h('ul', { id: 'list' }, items.value.map((item) => h('li', { class: 'it', key: item }, item))),
        h('input', {
          id: 'in',
          value: draft.value,
          onInput: (event) => { draft.value = event.target.value; },
        }),
        h('p', { id: 'echo' }, 'echo:' + draft.value));
  },
});

const app = createApp(App);
app.mount(document.getElementById('root'));
globalThis.dispose = () => app.unmount();
