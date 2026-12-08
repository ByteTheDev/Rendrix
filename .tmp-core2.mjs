import fs from 'node:fs';

const read = (p) => fs.readFileSync(p, 'utf8').replace(/\r\n/g, '\n');

// ---------------------------------------------------------------- paint: shared replaced quad
{
  const p = 'engine/crates/rendrix-core/src/paint.rs';
  let s = read(p);
  if (s.includes('fn replaced_quad')) {
    console.log('paint.rs: already patched');
  } else {
    const lines = s.split('\n');
    const start = lines.findIndex((l) => l.trim() === 'if engine.doc.tag(tag) == Some("img") {');
    if (start < 0) throw new Error('img paint block not found');
    // The block ends at the line closing that `if` (indent 16) after the push.
    let end = -1;
    for (let i = start + 1; i < lines.length; i++) {
      if (lines[i] === '                }') {
        end = i;
        break;
      }
    }
    if (end < 0) throw new Error('img paint block end not found');

    const block = [
      '                if engine.doc.tag(tag) == Some("img") {',
      '                    if let Some(img) = engine.doc.get_attr(tag, "src").and_then(|s| engine.image_entry(s)) {',
      '                        let radii = resolve_radii(style, b.width, b.height);',
      '                        if let Some(item) = replaced_quad(img.id, img.width as f32, img.height as f32, [content_x, content_y, content_w, content_h], radii, style) {',
      '                            self.list.push(item);',
      '                        }',
      '                    }',
      '                }',
      '                // A playing <video>: its current picture is a GPU texture keyed by the node, so it',
      '                // paints exactly like <img> — intrinsic size from the frame (which layout already',
      '                // used) and the same `object-fit` geometry.',
      '                if engine.doc.tag(tag) == Some("video") {',
      '                    if let Some((vw, vh)) = engine.video_size(tag) {',
      '                        let radii = resolve_radii(style, b.width, b.height);',
      '                        if let Some(item) = replaced_quad(rendrix_gfx::video_image_id(tag), vw as f32, vh as f32, [content_x, content_y, content_w, content_h], radii, style) {',
      '                            self.list.push(item);',
      '                        }',
      '                    }',
      '                }',
    ];
    lines.splice(start, end - start + 1, ...block);
    s = lines.join('\n');

    const helper = [
      '',
      "/// Place a replaced element's picture inside its content box, honouring `object-fit`.",
      '/// `<img>` and `<video>` both paint through this, so they cannot drift apart.',
      'fn replaced_quad(image: u32, iw: f32, ih: f32, content: [f32; 4], radii: [f32; 4], style: &ComputedStyle) -> Option<Item> {',
      '    let [content_x, content_y, dw, dh] = content;',
      '    if iw <= 0.0 || ih <= 0.0 || dw <= 0.0 || dh <= 0.0 {',
      '        return None;',
      '    }',
      '    let (mut r, mut uv) = ([content_x, content_y, dw, dh], [0.0, 0.0, 1.0, 1.0]);',
      '    match style.object_fit {',
      '        ObjectFit::Fill => {}',
      '        ObjectFit::Contain | ObjectFit::ScaleDown => {',
      '            let mut k = (dw / iw).min(dh / ih);',
      '            if style.object_fit == ObjectFit::ScaleDown {',
      '                k = k.min(1.0);',
      '            }',
      '            let (w, h) = (iw * k, ih * k);',
      '            r = [content_x + (dw - w) / 2.0, content_y + (dh - h) / 2.0, w, h];',
      '        }',
      '        ObjectFit::None => {',
      '            let (w, h) = (iw.min(dw), ih.min(dh));',
      '            r = [content_x + (dw - w) / 2.0, content_y + (dh - h) / 2.0, w, h];',
      '            uv = [(iw - w) / 2.0 / iw, (ih - h) / 2.0 / ih, w / iw, h / ih];',
      '        }',
      '        ObjectFit::Cover => {',
      '            let k = (dw / iw).max(dh / ih);',
      '            let (vw, vh) = (dw / k, dh / k);',
      '            uv = [(iw - vw) / 2.0 / iw, (ih - vh) / 2.0 / ih, vw / iw, vh / ih];',
      '        }',
      '    }',
      '    Some(Item::Image(ImageItem { image, rect: r, radii, uv }))',
      '}',
      '',
    ].join('\n');
    s = s.replace('use std::sync::Arc;\n', 'use std::sync::Arc;\n' + helper);
    fs.writeFileSync(p, s);
    console.log('paint.rs updated');
  }
}

// ---------------------------------------------------------------- rendrix-gfx: video texture id
{
  const p = 'engine/crates/rendrix-gfx/src/display.rs';
  let s = read(p);
  if (s.includes('fn video_image_id')) {
    console.log('gfx display.rs: already patched');
  } else {
    const old = 'pub fn canvas_image_id(node: u32) -> ImageId {\n    0x8000_0000 | (node & 0x7FFF_FFFF)\n}';
    if (!s.includes(old)) throw new Error('canvas_image_id not found');
    s = s.replace(
      old,
      old +
        '\n\n/// The GPU texture a `<video>` element shows, keyed by node so each new frame overwrites the\n' +
        '/// previous picture instead of allocating a texture per frame (and so it never collides with\n' +
        '/// decoded-image ids, which count up from 1).\n' +
        'pub fn video_image_id(node: u32) -> ImageId {\n    0xC000_0000 | (node & 0x7FFF_FFFF)\n}',
    );
    fs.writeFileSync(p, s);
    console.log('gfx display.rs updated');
  }
}

// ---------------------------------------------------------------- rendrix-gfx: upload path
{
  const p = 'engine/crates/rendrix-gfx/src/renderer.rs';
  let s = read(p);
  if (s.includes('pub fn upload_video')) {
    console.log('gfx renderer.rs: already patched');
  } else {
    const anchor = '    /// Current GPU target size, if one exists.\n    pub fn canvas_size(&self, node: u32) -> Option<(u32, u32)> {';
    if (!s.includes(anchor)) throw new Error('renderer anchor missing');
    const add = [
      '    /// Upload a `<video>` frame, reusing (or recreating on size change) the texture that',
      '    /// `video_image_id(node)` names: one texture per element, however many frames play.',
      '    pub fn upload_video(&mut self, node: u32, rgba: &[u8], width: u32, height: u32) {',
      '        if width == 0 || height == 0 {',
      '            return;',
      '        }',
      '        let id = crate::display::video_image_id(node);',
      '        let same_size = self.images.get(&id).is_some_and(|t| t.width == width && t.height == height);',
      '        if same_size {',
      '            let mut pm = rgba.to_vec();',
      '            Self::premultiply(&mut pm);',
      '            self.queue.write_texture(',
      '                self.images.get(&id).unwrap().texture.as_image_copy(),',
      '                &pm,',
      '                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) },',
      '                wgpu::Extent3d { width, height, depth_or_array_layers: 1 },',
      '            );',
      '        } else {',
      '            self.upload_image_as(id, rgba, width, height);',
      '        }',
      '    }',
      '',
      '    /// Drop a `<video>` element\'s texture (its element was released).',
      '    pub fn clear_video(&mut self, node: u32) {',
      '        self.images.remove(&crate::display::video_image_id(node));',
      '    }',
      '',
      '',
    ].join('\n');
    s = s.replace(anchor, add + anchor);
    fs.writeFileSync(p, s);
    console.log('gfx renderer.rs updated');
  }
}

// ---------------------------------------------------------------- shells: drain video uploads
{
  for (const p of ['engine/crates/rendrix-runtime/src/headless.rs', 'engine/crates/rendrix-runtime/src/window.rs', 'engine/crates/rendrix-web/src/lib.rs']) {
    let s = read(p);
    if (s.includes('take_video_uploads')) {
      console.log(p + ': already present');
      continue;
    }
    const m = /( *)for img in (engine[^\n]*)\.take_image_uploads\(\) \{\n( *)r\.upload_image_as\(img\.id, &img\.rgba, img\.width, img\.height\);\n( *)\}/.exec(s);
    if (!m) throw new Error('upload loop not found in ' + p);
    const indent = m[1];
    const target = m[2];
    const ins = `${m[0]}\n${indent}for frame in ${target}.take_video_uploads() {\n${indent}    r.upload_video(frame.node, &frame.rgba, frame.width, frame.height);\n${indent}}`;
    s = s.replace(m[0], ins);
    fs.writeFileSync(p, s);
    console.log(p + ': updated');
  }
}
