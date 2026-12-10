// 面板的公共 DOM 工具：不依赖任何面板状态，供各模块直接引用。
// 前端模块化的第一步，后续 api/state/ui-modal 依次从这里拆出。
const SVG_NS = 'http://www.w3.org/2000/svg';

export function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text != null) node.textContent = text;
  return node;
}

const ICON_PATHS = {
  play: ['M8.5 5.6v12.8L19 12z'],
  pencil: ['M4 20h4l10.4-10.4-4-4L4 16v4z', 'M14.4 5.6l4 4'],
  trash: ['M4 7h16', 'M9 7V4.6h6V7', 'M6.6 7l1 12.4h8.8l1-12.4', 'M10 11v5.4', 'M14 11v5.4'],
  plus: ['M12 5v14', 'M5 12h14'],
  bolt: ['M13.2 3 5.5 14h5l-1 7 8-11h-5l.7-7z'],
  refresh: ['M20 12a8 8 0 1 1-2.5-5.8', 'M19.6 4.2v5h-5'],
  save: ['M5 4.6h11l3.4 3.4v11.4H5z', 'M8.6 4.6v5h6v-5', 'M8.6 19.4v-5.2h6.8v5.2'],
  sun: [
    'M12 8.6a3.4 3.4 0 1 0 0 6.8 3.4 3.4 0 0 0 0-6.8z',
    'M12 3v2',
    'M12 19v2',
    'M3 12h2',
    'M19 12h2',
    'M5.6 5.6 7 7',
    'M17 17l1.4 1.4',
    'M18.4 5.6 17 7',
    'M7 17l-1.4 1.4',
  ],
  moon: ['M20 14.2A8.2 8.2 0 0 1 9.8 4a8.2 8.2 0 1 0 10.2 10.2z'],
  check: ['M5 12.5l4.5 4.5L19 7'],
  'chevron-up': ['M6 14.5l6-6 6 6'],
  'chevron-down': ['M6 9.5l6 6 6-6'],
  chevron: ['M9 6l6 6-6 6'],
  folder: ['M3.5 6.5h6.2l2 2.5h8.8v10h-17z'],
  home: ['M4 11.5 12 4.5l8 7', 'M6.5 10v9.5h11V10'],
  search: ['M11 4.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13z', 'M15.8 15.8 20 20'],
  alert: ['M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17z', 'M12 8v5', 'M12 16.3v.1'],
  'file-text': ['M7 3.5h7l4 4v13H7z', 'M14 3.5v4h4', 'M10 12h6', 'M10 15.5h6'],
  terminal: ['M4 5.5h16v13H4z', 'M7.5 10l2.5 2-2.5 2', 'M12.5 14h4'],
  close: ['M6 6l12 12', 'M18 6 6 18'],
  copy: ['M9.5 9.5h9v9h-9z', 'M5.5 15.5v-9h9'],
  logout: ['M14 4.5H5.5v15H14', 'M11.5 12h9', 'M17.5 8.5 21 12l-3.5 3.5'],
  back: ['M15 5l-7 7 7 7', 'M8 12h12'],
};

export function icon(name, extraClass) {
  const svg = document.createElementNS(SVG_NS, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('class', extraClass ? `icon ${extraClass}` : 'icon');
  svg.setAttribute('aria-hidden', 'true');
  for (const d of ICON_PATHS[name] || []) {
    const path = document.createElementNS(SVG_NS, 'path');
    path.setAttribute('d', d);
    svg.appendChild(path);
  }
  return svg;
}

export function button(className, label, iconName, onClick) {
  const node = element('button', className);
  node.type = 'button';
  if (iconName) node.appendChild(icon(iconName, 'icon-sm'));
  if (label) node.appendChild(document.createTextNode(label));
  if (onClick) node.addEventListener('click', onClick);
  return node;
}

export function iconButton(className, iconName, title, onClick) {
  const node = button(`icon-btn ${className}`, null, iconName, onClick);
  node.title = title;
  node.setAttribute('aria-label', title);
  return node;
}
