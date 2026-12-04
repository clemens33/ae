// Run inside the actual ae page. Chrome parses the served app.css and resolves
// its cascade. Canvas normalizes CSS colours without creating inline styles.
({ mode, system, action }) => {
  const names = ['auto', 'light', 'dark', 'darcula'];
  const root = document.documentElement;
  const selects = [...document.querySelectorAll('select')];
  const picker = selects.find(select => [...select.options].some(option => option.value === 'darcula'));
  if (!picker) return { ok: false, saw: 'No scheme selector in the served page' };
  const options = [...picker.options];
  const size = picker.getBoundingClientRect();
  const name = [
    picker.getAttribute('aria-label'), picker.title,
    ...[...picker.labels].map(label => label.textContent),
    ...(picker.getAttribute('aria-labelledby') || '').split(/\s+/)
      .map(id => document.getElementById(id)?.textContent),
  ].some(text => text?.trim());
  const valid = options.length === names.length && names.every(id => options.some(option =>
    option.value === id && !option.disabled && option.textContent.toLowerCase().includes(id)));
  if (!valid || !name || !size.width || !size.height || picker.disabled ||
      getComputedStyle(picker).visibility !== 'visible') {
    return { ok: false, saw: { options: options.map(option => [option.value, option.textContent]), name,
      width: size.width, height: size.height, disabled: picker.disabled } };
  }
  if (action === 'choose') {
    picker.value = mode;
    picker.dispatchEvent(new Event('input', { bubbles: true }));
    picker.dispatchEvent(new Event('change', { bubbles: true }));
  }
  const active = root.getAttribute('data-scheme');
  const stored = localStorage.getItem('ae-web-scheme');
  const systemDark = matchMedia('(prefers-color-scheme: dark)').matches;
  if (picker.value !== mode || (active !== mode && !(mode === 'auto' && active === null)) ||
      systemDark !== (system === 'dark') || (action === 'choose' && stored !== mode)) {
    return { ok: false, saw: { mode, system, action, selected: picker.value, active, stored, systemDark } };
  }

  const canvas = document.createElement('canvas').getContext('2d');
  const rgb = value => {
    if (!value) return null;
    canvas.fillStyle = '#010203';
    canvas.fillStyle = value;
    const parsed = canvas.fillStyle;
    canvas.fillStyle = '#040506';
    canvas.fillStyle = value;
    return parsed === canvas.fillStyle && /^#[\da-f]{6}$/i.test(parsed)
      ? parsed.slice(1).match(/../g).map(channel => parseInt(channel, 16)) : null;
  };
  const luminance = color => color.map(value => value / 255)
    .map(value => value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4)
    .reduce((light, value, i) => light + value * [0.2126, 0.7152, 0.0722][i], 0);
  const ratio = (ink, fill) => {
    if (!ink || !fill) return 0;
    const a = luminance(ink), b = luminance(fill);
    return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
  };
  const equal = (a, b) => !!a && !!b && a.join(',') === b.join(',');
  const css = (node, pseudo) => getComputedStyle(node, pseudo);
  const surface = node => {
    for (let at = node; at; at = at.parentElement) {
      const fill = css(at).backgroundColor;
      if (css(at).opacity !== '1' || css(at).filter !== 'none' || css(at).backgroundImage !== 'none') return null;
      if (fill !== 'rgba(0, 0, 0, 0)') return rgb(fill);
    }
    return null;
  };
  const palette = [...document.styleSheets].find(sheet => sheet.href === location.origin + '/assets/app.css');
  const declarations = rules => [...rules].flatMap(rule => {
    if (rule instanceof CSSStyleRule) return root.matches(rule.selectorText) ? [rule.style] : [];
    if (rule instanceof CSSMediaRule && matchMedia(rule.conditionText).matches) return declarations(rule.cssRules);
    return [];
  });
  const applied = palette ? declarations(palette.cssRules) : [];
  const token = name => rgb(css(root).getPropertyValue('--' + name));
  const roles = ['chat-agent-bg', 'chat-own-bg', 'chat-heading', 'chat-strong', 'chat-emphasis', 'chat-link',
    'chat-own-link', 'chat-inline-code-ink', 'chat-inline-code-bg', 'chat-block-code-ink', 'chat-block-code-bg',
    'chat-marker', 'chat-tag', 'chat-own-tag', 'board-item-ink', 'board-item-bg'];
  const missing = roles.filter(role => !token(role) || !applied.some(style => style.getPropertyValue('--' + role)));
  const tables = [];
  const sample = (role, nodes, ink, fill, pseudo) => {
    const expectedInk = ink && token(ink), expectedFill = fill && token(fill);
    const colors = [...nodes].map(node => {
      const color = rgb(css(node, pseudo).color);
      const background = surface(node);
      return { ink: color, fill: background, ratio: ratio(color, background),
        wired: (!ink || equal(color, expectedInk)) && (!fill || equal(background, expectedFill)) };
    });
    tables.push({ role, ok: colors.length > 0 && colors.every(item => item.wired && item.ratio >= 4.5), colors });
  };
  const nodes = selector => document.querySelectorAll(selector);
  const agent = '.stream .msg.k-answer .bub';
  const own = '.stream .msg.you .bub';
  sample('agent turn', nodes(agent), 'ink', 'chat-agent-bg');
  sample('own turn', nodes(own), 'ink', 'chat-own-bg');
  sample('heading', nodes(agent + ' .head strong'), 'chat-heading', 'chat-agent-bg');
  sample('strong', nodes(agent + ' :not(.head) > strong'), 'chat-strong', 'chat-agent-bg');
  sample('emphasis', nodes(agent + ' em'), 'chat-emphasis', 'chat-agent-bg');
  sample('agent link', nodes(agent + ' a'), 'chat-link', 'chat-agent-bg');
  sample('own link', nodes(own + ' a'), 'chat-own-link', 'chat-own-bg');
  sample('inline code', nodes(agent + ' :not(pre) > code'), 'chat-inline-code-ink', 'chat-inline-code-bg');
  sample('code block', nodes(agent + ' pre'), 'chat-block-code-ink', 'chat-block-code-bg');
  sample('list marker', nodes(agent + ' li'), 'chat-marker', 'chat-agent-bg', '::marker');
  sample('agent topic tag', nodes('.stream .msg.k-said .bub .lead-tag'), 'chat-tag', 'chat-agent-bg');
  sample('own topic tag', nodes(own + ' .lead-tag'), 'chat-own-tag', 'chat-own-bg');
  sample('in-chat board item', nodes('.stream :is(.msg.k-card, .msg.k-needs_you) .bub'), 'board-item-ink', 'board-item-bg');
  sample('Overview decision', nodes('[data-section=decisions] [data-item] .dq-text'));
  sample('Overview decision tag', nodes('[data-section=decisions] [data-item] .link'));

  const pickerStyle = css(picker);
  const outer = surface(picker.parentElement);
  const inner = surface(picker);
  const control = {
    label: ratio(rgb(pickerStyle.color), inner),
    boundary: Math.max(ratio(inner, outer), ...['Top', 'Right', 'Bottom', 'Left'].map(side =>
      parseFloat(pickerStyle['border' + side + 'Width']) > 0 &&
      !['none', 'hidden'].includes(pickerStyle['border' + side + 'Style'])
        ? ratio(rgb(pickerStyle['border' + side + 'Color']), outer) : 0)),
  };
  const inline = nodes('style, [style]').length;
  const body = rgb(css(document.body).backgroundColor);
  const defaultBody = rgb(systemDark ? '#2b2b2b' : '#f7f8fa');
  const explicitBody = rgb(mode === 'light' ? '#f7f8fa' : '#2b2b2b');
  const rightBody = equal(body, mode === 'auto' ? defaultBody : explicitBody);
  const seen = { mode, system, active, stored, missing, tables, control, inline, body, rightBody };
  return { ok: rightBody && missing.length === 0 && tables.every(row => row.ok) &&
    control.label >= 4.5 && control.boundary >= 3 && inline === 0, saw: seen };
}
