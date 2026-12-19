"""Images workflows verify exported pixels with Pillow, independent of GDS rendering."""

import base64
import io
from urllib.parse import quote

from PIL import Image, ImageChops
import pytest

from driver import eventually

pytestmark = pytest.mark.images


def test_I01_gallery_navigation_and_panels(case):
    original = case.sample_image('01-first.png')
    case.sample_image('02-second.png', (60, 90))
    case.launch('images', case.path('01-first.png'))
    case.expect('01-first.png', 'image')
    case.expect(contains='80 × 48')
    case.key('right')
    case.expect('02-second.png', 'image')
    case.expect(contains='60 × 90')
    case.key('left')
    case.expect('01-first.png', 'image')
    case.key('down')
    case.expect('02-second.png', 'image')
    case.key('up')
    case.expect('01-first.png', 'image')
    case.key('ctrl+p')
    case.expect_state('Open right sidebar', 'pressed', False)
    case.key('ctrl+b')
    case.expect_state('Toggle Sidebar', 'pressed', False)
    case.activate('02-second.png', 'button')
    case.expect('02-second.png', 'image')
    case.activate('01-first.png', 'button')
    case.key('ctrl+1')
    case.expect('01-first.png', 'image')
    case.expect_image('01-first.png', original)
    case.checkpoint('gallery')


def test_I02_rotate_undo_redo_save_and_reopen(case):
    original = case.sample_image('original.png')
    case.launch('images', case.path('original.png'))
    case.expect('original.png', 'image')
    case.key('ctrl+r')
    case.expect(contains='48 × 80')
    case.key('ctrl+z')
    case.expect(contains='80 × 48')
    case.key('ctrl+shift+z')
    case.expect(contains='48 × 80')
    case.key('ctrl+s')
    case.expect_image('original.png', original.transpose(Image.Transpose.ROTATE_270))
    case.quit()
    case.launch('images', case.path('original.png'))
    case.expect('original.png', 'image')
    case.expect(contains='48 × 80')


def test_I03_flip_save_preserves_exact_pixels(case):
    original = case.sample_image('original.png')
    case.launch('images', case.path('original.png'))
    case.expect('original.png', 'image')
    case.key('ctrl+m')
    case.key('ctrl+s')
    case.expect_image('original.png', original.transpose(Image.Transpose.FLIP_LEFT_RIGHT))


def test_I04_copy_image_to_real_desktop_clipboard(case):
    original = case.sample_image('original.png')
    case.launch('images', case.path('original.png'))
    case.expect('original.png', 'image')
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')
    with case.step('Read image/png through guest Wayland clipboard'):
        encoded = case.desktop.call('clipboard', mime='image/png')
        copied = Image.open(io.BytesIO(base64.b64decode(encoded))).convert('RGBA')
        assert copied.size == original.size
        assert copied.tobytes() == original.tobytes()


def test_I05_stdin_capture_save_and_exit(case):
    original = case.sample_image('capture-source.png')
    case.launch('images', '--stdin', '--output', case.path('saved.png'), '--early-exit',
                stdin=case.path('capture-source.png'))
    case.expect(role='image')
    case.key('ctrl+s')
    case.expect_image('saved.png', original)
    eventually(lambda: case.desktop.call('alive', pid=case.pid), lambda alive: not alive,
               'capture exits after save')
    case.expect_exit(0)
    case.expect_image('capture-source.png', original)


def test_I06_rename_image_preserves_contents(case):
    original = case.sample_image('original.png')
    case.launch('images', case.path('original.png'))
    case.expect('original.png', 'image')
    case.key('ctrl+l')
    case.expect_entry()
    case.type('uncommitted.png')
    case.key('tab')
    case.expect('Rename File', 'entry', present=False)
    case.expect('original.png', 'label')
    case.expect_file('uncommitted.png', exists=False)
    case.key('ctrl+l')
    case.expect_entry()
    case.key('ctrl+a')
    case.type('renamed.png')
    case.key('enter')
    case.expect('renamed.png', 'image')
    case.expect_image('renamed.png', original)
    case.expect_file('original.png', exists=False)


def test_I07_external_change_blocks_overwrite(case):
    case.sample_image('original.png')
    case.launch('images', case.path('original.png'))
    case.expect('original.png', 'image')
    case.key('ctrl+r')
    case.expect(contains='48 × 80')
    external = case.sample_image('original.png', (30, 20))
    case.key('ctrl+s')
    case.expect(contains='was modified externally', role='notification')
    case.expect_image('original.png', external)


def test_I08_settings_return_to_document(case):
    original = case.sample_image('original.png')
    case.launch('images', case.path('original.png'))
    case.expect('original.png', 'image')
    case.key('ctrl+comma')
    case.expect('Appearance', 'heading')
    case.key('ctrl+tab')
    case.expect('Viewer', 'heading')
    case.activate('Export & Privacy', 'button')
    case.expect('Export & Privacy', 'heading')
    case.expect('JPEG Export Quality', 'slider')
    case.checkpoint('export-settings')
    case.key('ctrl+shift+tab')
    case.expect('Viewer', 'heading')
    case.activate('Appearance', 'button')
    case.key('escape')
    case.expect('original.png', 'image')
    case.expect_image('original.png', original)


def test_I09_crop_with_real_pointer_and_save(case):
    original = case.coordinate_image('original.png')
    case.launch('images', case.path('original.png'))
    case.expect('original.png', 'image')
    target = case.image_target(original)
    case.key('c')
    case.drag_image(target, (40, 30), (240, 150))
    case.activate('Apply Crop')
    case.expect('Apply Crop', present=False)
    width, height = case.image_dimensions()
    # Absolute tablet coordinates can straddle a pixel boundary by less than one pixel.
    assert 198 <= width <= 202 and 118 <= height <= 122
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    cropped = Image.open(io.BytesIO(case.desktop.read(case.path('original.png')))).convert('RGBA')
    left, top, _, _ = cropped.getpixel((0, 0))
    assert 39 <= left <= 41 and 29 <= top <= 31
    assert 239 <= left + width <= 241 and 149 <= top + height <= 151
    case.expect_image('original.png', original.crop((left, top, left + width, top + height)))


def test_I10_rectangle_annotation_is_exported(case):
    original = case.sample_image('original.png', (320, 200))
    case.launch('images', case.path('original.png'))
    case.expect('original.png', 'image')
    target = case.image_target(original)
    case.key('r')
    case.drag_image(target, (40, 30), (240, 150))
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    with case.step('Verify annotation pixels and unchanged surrounding content'):
        saved = Image.open(io.BytesIO(case.desktop.read(case.path('original.png')))).convert('RGB')
        assert saved.size == original.size
        changes = ImageChops.difference(saved, original.convert('RGB'))
        bounds = changes.getbbox()
        assert bounds is not None, 'Saved annotation must change pixels'
        assert 30 <= bounds[0] <= 45 and 20 <= bounds[1] <= 35
        assert 235 <= bounds[2] <= 250 and 145 <= bounds[3] <= 160
        assert changes.crop((135, 25, 145, 35)).getbbox() is not None
        assert changes.crop((35, 85, 45, 95)).getbbox() is not None
        assert changes.crop((130, 80, 150, 100)).getbbox() is None
        assert changes.crop((0, 0, 320, 15)).getbbox() is None
        assert changes.crop((0, 170, 320, 200)).getbbox() is None


def test_I11_move_annotation_and_repeat_delete_safety(case):
    original = case.sample_image('original.png', (320, 200))
    case.launch('images', case.path('original.png'))
    case.expect('original.png', 'image')
    target = case.image_target(original)
    case.key('r')
    case.drag_image(target, (40, 30), (120, 90))
    case.key('v')
    # Drag on the top stroke away from NW (40, 30) and N (80, 30) handles to translate (+100, +50).
    case.drag_image(target, (60, 30), (160, 80))
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')
    with case.step('Verify moved rectangle pixels in guest Wayland clipboard'):
        encoded = case.desktop.call('clipboard', mime='image/png')
        copied = Image.open(io.BytesIO(base64.b64decode(encoded))).convert('RGBA')
        assert copied.size == original.size
        changes = ImageChops.difference(copied.convert('RGB'), original.convert('RGB'))
        assert changes.crop((35, 25, 75, 35)).getbbox() is None
        assert changes.crop((35, 25, 125, 95)).getbbox() is None
        assert changes.crop((135, 75, 225, 145)).getbbox() is not None
        assert changes.crop((175, 75, 185, 86)).getbbox() is not None
        assert changes.crop((135, 105, 146, 115)).getbbox() is not None
        assert changes.crop((170, 105, 190, 115)).getbbox() is None
        assert changes.crop((0, 0, 320, 65)).getbbox() is None
        assert changes.crop((0, 155, 320, 200)).getbbox() is None
    case.key('delete')
    case.key('delete')
    case.key('delete')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    case.expect_file('original.png', exists=True)
    case.expect_empty_trash()
    case.expect_image('original.png', original)


def test_I12_rotate_and_crop_preserve_annotations(case):
    original = case.sample_image('original.png', (320, 200))
    case.launch('images', case.path('original.png'))
    case.expect('original.png', 'image')
    target = case.image_target(original)
    case.key('r')
    case.drag_image(target, (60, 40), (160, 120))
    case.key('escape')
    case.key('escape')
    case.key('ctrl+r')
    case.expect(contains='200 × 320')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    with case.step('Verify rotated rectangle strokes and unchanged background'):
        expected_base = original.transpose(Image.Transpose.ROTATE_270).convert('RGB')
        saved = Image.open(io.BytesIO(case.desktop.read(case.path('original.png')))).convert('RGB')
        assert saved.size == (200, 320)
        changes = ImageChops.difference(saved, expected_base)
        bounds = changes.getbbox()
        assert bounds is not None, 'Rotated annotation must change pixels'
        assert 74 <= bounds[0] <= 85 and 54 <= bounds[1] <= 65
        assert 155 <= bounds[2] <= 166 and 155 <= bounds[3] <= 166
        assert changes.crop((115, 55, 125, 66)).getbbox() is not None
        assert changes.crop((75, 105, 86, 115)).getbbox() is not None
        assert changes.crop((95, 75, 145, 145)).getbbox() is None
        assert changes.crop((0, 0, 70, 320)).getbbox() is None
        assert changes.crop((170, 0, 200, 320)).getbbox() is None
    case.quit()
    crop_src = case.coordinate_image('crop-source.png')
    case.launch('images', case.path('crop-source.png'))
    case.expect('crop-source.png', 'image')
    crop_target = case.image_target(crop_src)
    case.key('r')
    case.drag_image(crop_target, (60, 40), (160, 120))
    case.key('escape')
    case.key('c')
    case.drag_image(crop_target, (90, 20), (240, 160))
    case.activate('Apply Crop')
    case.expect('Apply Crop', present=False)
    width, height = case.image_dimensions()
    assert 148 <= width <= 152 and 138 <= height <= 142
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')
    with case.step('Verify cropped clipboard retains clipped rectangle without border artifacts'):
        encoded = case.desktop.call('clipboard', mime='image/png')
        cropped = Image.open(io.BytesIO(base64.b64decode(encoded))).convert('RGBA')
        assert cropped.size == (width, height)
        left, top, blue, _ = cropped.getpixel((0, 0))
        assert blue == 123 and 89 <= left <= 91 and 19 <= top <= 21
        expected_crop = crop_src.crop((left, top, left + width, top + height)).convert('RGB')
        crop_changes = ImageChops.difference(cropped.convert('RGB'), expected_crop)
        assert crop_changes.crop((20, 40 - top - 5, 45, 40 - top + 6)).getbbox() is not None
        assert crop_changes.crop((160 - left - 5, 50, 160 - left + 6, 70)).getbbox() is not None
        assert crop_changes.crop((20, 120 - top - 5, 45, 120 - top + 6)).getbbox() is not None
        assert crop_changes.crop((0, 40 - top + 8, 6, 120 - top - 8)).getbbox() is None
        assert crop_changes.crop((15, 40 - top + 8, 160 - left - 10, 120 - top - 8)).getbbox() is None
        assert crop_changes.crop((160 - left + 8, 0, width, height)).getbbox() is None
    case.key('ctrl+z')
    case.expect(contains='320 × 200')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    with case.step('Verify crop undo restores complete rectangle'):
        restored = Image.open(io.BytesIO(case.desktop.read(case.path('crop-source.png')))).convert('RGB')
        assert restored.size == (320, 200)
        restored_changes = ImageChops.difference(restored, crop_src.convert('RGB'))
        assert restored_changes.crop((55, 70, 66, 90)).getbbox() is not None
        assert restored_changes.crop((155, 70, 166, 90)).getbbox() is not None
        assert restored_changes.crop((75, 55, 145, 105)).getbbox() is None


def test_I13_text_draft_saved_from_focused_editor(case):
    original = case.sample_image('text.png', (320, 200))
    case.launch('images', case.path('text.png'))
    case.expect('text.png', 'image')
    target = case.image_target(original)
    case.key('t')
    x, y = target['x'] + 70, target['y'] + 50
    case.desktop.pointer(x, y, target['screen'], True)
    case.desktop.pointer(x, y, target['screen'], False)
    case.expect('Add Text', 'button')
    case.expect_entry()
    entry = case.expect('Text', 'entry')[0]['bounds']
    cancel = case.expect('Cancel', 'button')[0]['bounds']
    apply = case.expect('Add Text', 'button')[0]['bounds']
    assert cancel[1] >= entry[1] + entry[3] - 1 and apply[1] == cancel[1]
    assert cancel[0] < apply[0]
    case.type('discard')
    case.checkpoint('text-editor')
    case.activate('Cancel', 'button')
    case.expect('Add Text', present=False)
    case.desktop.pointer(x, y, target['screen'], True)
    case.desktop.pointer(x, y, target['screen'], False)
    case.expect_entry()
    case.type('GDS')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    saved = Image.open(io.BytesIO(case.desktop.read(case.path('text.png')))).convert('RGB')
    changes = ImageChops.difference(saved, original.convert('RGB'))
    bounds = changes.getbbox()
    assert bounds is not None
    assert 65 <= bounds[0] < bounds[2] <= 145 and 30 <= bounds[1] < 50 < bounds[3] <= 75


def test_I14_cancel_pending_drag_before_clipboard_export(case):
    original = case.sample_image('draft.png', (320, 200))
    case.launch('images', case.path('draft.png'))
    case.expect('draft.png', 'image')
    target = case.image_target(original)
    case.key('r')
    case.activate('Copy Image', focus=True)
    case.desktop.pointer(target['x'] + 30, target['y'] + 30, target['screen'], True)
    try:
        case.expect_state('draft.png', 'focused')
        case.desktop.pointer(target['x'] + 170, target['y'] + 120, target['screen'])
        case.key('ctrl+c')
        case.expect('Copied image to clipboard')
    finally:
        case.desktop.pointer(target['x'] + 170, target['y'] + 120, target['screen'], False)
    encoded = case.desktop.call('clipboard', mime='image/png')
    copied = Image.open(io.BytesIO(base64.b64decode(encoded))).convert('RGBA')
    assert copied.size == original.size and copied.tobytes() == original.tobytes()
    case.quit()
    case.expect_image('draft.png', original)


def test_I15_app_menu_and_discard_confirmation(case):
    original = case.sample_image('first.png')
    case.sample_image('next.png')
    case.launch('images', case.path('first.png'))
    case.expect('first.png', 'image')
    case.activate('Application Menu')
    case.activate('Settings')
    case.expect('Viewer')
    case.key('escape')
    case.expect('first.png', 'image')
    case.key('ctrl+r')
    case.expect(contains='48 × 80')
    case.key('right')
    def action_widths():
        actions = {n['name']: n['bounds'][2] for n in case.tree()
                   if n['role'] == 'button' and 'showing' in n['states']}
        return (actions.get('Keep Editing', 0), actions.get('Discard', 0))

    case.expect('Keep Editing', 'button')
    widths = action_widths()
    alt = {'type': 'qcode', 'data': 'alt'}
    case.desktop.qmp([{'type': 'key', 'data': {'key': alt, 'down': True}}])
    try:
        eventually(action_widths, lambda w: w[0] > widths[0] and w[1] > widths[1],
                   'both dialog buttons reveal their shortcut hints')
        case.checkpoint('discard-shortcuts')
    finally:
        case.desktop.qmp([{'type': 'key', 'data': {'key': alt, 'down': False}}])
    case.key('alt+c')
    case.expect('Keep Editing', present=False)
    case.expect(contains='48 × 80')
    case.key('right')
    case.expect('Discard', 'button')
    case.key('alt+a')
    case.expect('next.png', 'image')
    case.expect_image('first.png', original)


def test_I16_privacy_draft_survives_pixel_export(case):
    original = case.sample_image('private.png')
    exif = Image.Exif()
    exif[315] = 'Photographer'
    exif[305] = 'Private workstation'
    payload = io.BytesIO()
    original.save(payload, format='PNG', exif=exif)
    case.write('private.png', payload.getvalue())
    case.launch('images', case.path('private.png'))
    case.expect('private.png', 'image')
    case.key('ctrl+r')
    case.expect(contains='48 × 80')
    case.activate('Clear Metadata')
    case.expect('Privacy tags cleared in draft; save to apply.')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    case.expect_image('private.png', original.transpose(Image.Transpose.ROTATE_270))
    saved = Image.open(io.BytesIO(case.desktop.read(case.path('private.png'))))
    assert 315 not in saved.getexif() and 305 not in saved.getexif()


def test_I17_checkerboard_is_display_only(case):
    base = case.sample_image('a.png', (320, 200))
    transparent = base.copy()
    transparent.paste((0, 0, 0, 0), (0, 0, 96, 64))
    output = io.BytesIO()
    transparent.save(output, format='PNG')
    case.write('b.png', output.getvalue())
    case.launch('images', case.path('a.png'))
    case.expect('a.png', 'image')
    target = case.image_target(base)
    case.key('right')
    case.expect('b.png', 'image')
    case.key('ctrl+1')

    def backdrop(name):
        path = case.artifacts / name
        case.desktop.screenshot(path)
        with Image.open(path) as screen:
            x, y = target['x'], target['y']
            # Match opaque pixels too, so a blank or displaced canvas cannot pass.
            screen = screen.convert('RGB')
            if screen.getpixel((x + 110, y + 60)) != base.getpixel((110, 60))[:3]:
                return set()
            patch = screen.crop((x + 3, y + 3, x + 50, y + 35))
            return {color for _, color in patch.getcolors(patch.width * patch.height)}

    eventually(lambda: backdrop('checkerboard-on.png'), lambda colors: len(colors) == 2,
               'two alternating square colors behind transparent pixels')
    case.key('ctrl+comma')
    case.activate('Viewer', 'button')
    case.activate('Alpha checkerboard backdrop', 'toggle button')
    case.key('escape')
    case.expect('b.png', 'image')
    case.key('ctrl+1')
    eventually(lambda: backdrop('checkerboard-off.png'), lambda colors: len(colors) == 1,
               'solid backdrop after disabling checkerboard')
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')
    copied = Image.open(io.BytesIO(base64.b64decode(case.desktop.call('clipboard', mime='image/png'))))
    assert copied.convert('RGBA').tobytes() == transparent.tobytes()


def test_I18_fixed_right_panel_collapses_and_persists(case):
    case.sample_image('panel.png')
    case.launch('images', case.path('panel.png'))
    before = case.expect('panel.png', 'image')[0]['bounds'][2]
    case.expect('Resize properties panel', present=False)
    case.activate('Application Menu')
    case.expect('Settings', 'menu item')
    case.expect('Collapse right sidebar', 'menu item', present=False)
    case.key('escape')
    case.activate('Collapse right sidebar')
    case.expect_state('Open right sidebar', 'pressed', False)

    def viewport_width():
        return next((n['bounds'][2] for n in case.tree() if n['name'] == 'panel.png'
                     and n['role'] == 'image' and 'showing' in n['states']), None)

    collapsed = eventually(viewport_width, lambda width: width is not None and width >= before + 216,
                           'collapsing the right panel releases its width')
    case.quit()
    case.launch('images', case.path('panel.png'))
    case.expect_state('Open right sidebar', 'pressed', False)
    eventually(viewport_width, lambda width: width == collapsed, 'restored collapsed panel')
    case.key('ctrl+p')
    case.expect_state('Collapse right sidebar', 'pressed', True)
    eventually(viewport_width, lambda width: width == before, 'restored open panel width')


def expect_style_value(case, name, value):
    eventually(case.tree, lambda nodes: any(n['name'] == name and n['description'] == value
               and 'showing' in n['states'] for n in nodes), f'{name} shows {value}')


def test_I19_ring_and_triangle_color_applies_to_annotations(case):
    original = case.sample_image('palette.png', (320, 200))
    case.launch('images', case.path('palette.png'))
    case.expect('palette.png', 'image')
    target = case.image_target(original)
    viewport = case.expect('palette.png', 'image')[0]['bounds']
    # AT-SPI reports window coordinates. Locate the screen origin via the 1:1 image.
    window_x = target['x'] - viewport[0] - round((viewport[2] - original.width) / 2)
    window_y = target['y'] - viewport[1] - round((viewport[3] - original.height) / 2)

    def pick_color(start, end):
        x, y, w, h = case.expect('Color selector')[0]['bounds']
        def ring_bounds():
            path = case.artifacts / 'wheel.png'
            case.desktop.screenshot(path)
            with Image.open(path) as shot:
                # Locate the painted ring, including the popover opening transition.
                box = (window_x + x - 12, window_y + y - 12, window_x + x + w + 12, window_y + y + h + 12)
                _, saturation, value = shot.crop(box).convert('HSV').split()
                saturated = saturation.point(lambda s: 255 if s >= 248 else 0)
                bright = value.point(lambda v: 255 if v >= 248 else 0)
                bounds = ImageChops.darker(saturated, bright).getbbox()
                if bounds and abs((bounds[2] - bounds[0]) - (bounds[3] - bounds[1])) < 4:
                    return (box[0] + (bounds[0] + bounds[2]) / 2,
                            box[1] + (bounds[1] + bounds[3]) / 2,
                            (bounds[2] - bounds[0]) / 2)

        cx, cy, radius = eventually(ring_bounds, lambda b: b and b[2] > min(w, h) * 0.43,
                                    'visible color wheel')
        def point(offset):
            return round(cx + offset[0] * radius), round(cy + offset[1] * radius)

        case.desktop.pointer(*point(start), target['screen'])
        case.desktop.pointer(*point(start), target['screen'], True)
        case.expect_state('Color selector', 'focused')
        case.desktop.pointer(*point(end), target['screen'])
        case.desktop.pointer(*point(end), target['screen'], False)

    case.key('r')
    case.expect_state('#EF4444', 'pressed')
    case.activate('Choose color', 'toggle button')
    case.expect_state('Choose color', 'pressed')
    case.expect_state('#EF4444', 'pressed', False)
    # Green is one third of a clockwise turn from red at twelve o'clock.
    pick_color((0, -0.9), (0.90 * 0.866, 0.90 * 0.5))
    pick_color((0, 0), (0.62 * 0.866, 0.62 * 0.5))
    case.key('escape')
    case.expect('Color selector', present=False)
    case.expect_state('Choose color', 'pressed')
    case.drag_image(target, (40, 30), (180, 130))
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')

    def stroke():
        data = case.desktop.call('clipboard', mime='image/png')
        return Image.open(io.BytesIO(base64.b64decode(data))).convert('RGB').getpixel((110, 30))

    green = stroke()
    assert green[1] > 225 and green[0] < 42 and green[2] < 42, green
    # The center mixes equal parts pure green, white and black. Recolor the existing rectangle.
    case.key('v')
    case.activate('Choose color', 'toggle button')
    pick_color((0.2, 0.1), (0, 0))
    case.checkpoint('color-selector')
    case.key('escape')
    case.expect('Color selector', present=False)
    case.key('ctrl+c')
    eventually(stroke, lambda rgb: 65 < rgb[0] < 110 and 145 < rgb[1] < 195 and 65 < rgb[2] < 110,
               'triangle changes the selected stroke to muted green')
    case.key('ctrl+z')
    case.key('ctrl+c')
    eventually(stroke, lambda rgb: rgb == green, 'undo restores the previous stroke color')


def test_I20_blur_previews_before_release_and_preserves_surrounding_pixels(case):
    original = case.sample_image('preview.png', (696, 288))
    case.launch('images', case.path('preview.png'))
    case.expect('preview.png', 'image')
    # Tiling compositors (e.g. Umbriel) can open windows narrower than 696px + sidebars.
    if any(n['name'] == 'Maximize window' and 'showing' in n['states'] for n in case.tree()):
        case.activate('Maximize window', 'button')
        case.expect('Restore window', 'button')
    target = case.image_target(original)
    case.key('b')
    case.expect_state('Blur', 'pressed')
    case.activate('Copy Image', focus=True)
    case.expect_state('Copy Image', 'focused')
    x, y = target['x'], target['y']
    case.desktop.pointer(x + 185, y + 48, target['screen'], True)
    case.expect_state('preview.png', 'focused')
    case.desktop.pointer(x + 290, y + 124, target['screen'])

    def observe():
        path = case.artifacts / 'blur-preview.png'
        case.desktop.screenshot(path)
        with Image.open(path) as frame:
            frame = frame.convert('RGB')
            # Sample an untouched point in the changed tile, and one in a neighboring tile.
            assert frame.getpixel((x + 20, y + 25)) == original.getpixel((20, 25))[:3]
            assert frame.getpixel((x + 588, y + 80)) == original.getpixel((588, 80))[:3]
            return frame.getpixel((x + 231, y + 85))

    preview = eventually(observe, lambda rgb: 55 < rgb[0] < 180 and 90 < rgb[2] < 215,
                         'the sharp blue-orange edge blurs while the pointer is still down')
    case.desktop.pointer(x + 290, y + 124, target['screen'], False)
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')
    data = case.desktop.call('clipboard', mime='image/png')
    with Image.open(io.BytesIO(base64.b64decode(data))) as exported:
        assert preview == exported.convert('RGB').getpixel((231, 85))
    assert observe() == preview


def test_I21_shared_style_controls_custom_stroke_and_tool_defaults(case):
    original = case.sample_image('styles.png', (320, 200))
    case.launch('images', case.path('styles.png'))
    case.expect('styles.png', 'image')
    target = case.image_target(original)
    properties_y = case.expect('Properties', 'heading')[0]['bounds'][1]

    def bounds(name, role):
        return case.expect(name, role)[0]['bounds']

    case.key('r')
    case.expect('Tool style')
    expect_style_value(case, 'Stroke · Custom', '3 px')
    assert len(case.expect('Choose color', 'toggle button')) == 1
    case.expect('Color selector', present=False)
    color = bounds('Color', 'label')
    stroke = bounds('Stroke', 'label')
    fmt = bounds('Format', 'label')
    dimensions = bounds('Dimensions', 'label')
    tool = bounds('Tool style', 'heading')
    properties = bounds('Properties', 'heading')
    assert color[0] == stroke[0] == fmt[0] == dimensions[0] == tool[0] == properties[0]
    assert color[1] - tool[1] == fmt[1] - properties[1]
    assert stroke[1] - color[1] == dimensions[1] - fmt[1]
    picker = bounds('Choose color', 'toggle button')
    custom = bounds('Stroke · Custom', 'toggle button')
    first_swatch = bounds('#EF4444', 'toggle button')
    first_size = bounds('Stroke 2', 'toggle button')
    assert color[0] + color[2] <= first_swatch[0] < picker[0]
    assert stroke[0] + stroke[2] <= first_size[0] < custom[0]
    assert abs(color[1] + color[3] / 2 - (picker[1] + picker[3] / 2)) <= 1
    assert abs(stroke[1] + stroke[3] / 2 - (custom[1] + custom[3] / 2)) <= 1
    assert picker[3] == custom[3] and abs(picker[0] + picker[2] - custom[0] - custom[2]) <= 1
    case.expect('#EF4444', 'label', present=False)
    case.activate('#F59E0B', 'toggle button')
    case.expect_state('#F59E0B', 'pressed')
    case.expect_state('Choose color', 'pressed', False)
    expect_style_value(case, 'Choose color', '#F59E0B')
    case.activate('Stroke 6', 'toggle button')
    expect_style_value(case, 'Stroke · Custom', '3 px')
    case.drag_image(target, (40, 30), (180, 130))
    case.expect('1 selected')
    assert len(case.expect('Choose color', 'toggle button')) == 1
    assert case.expect('Properties', 'heading')[0]['bounds'][1] == properties_y
    expect_style_value(case, 'Choose color', '#F59E0B')
    expect_style_value(case, 'Stroke · Custom', '3 px')

    def enter_width(value):
        case.activate('Stroke · Custom', 'toggle button')
        case.expect_entry()
        case.type(value)

    case.activate('#3B82F6', 'toggle button')
    case.key('v')
    case.expect('Object style', 'heading')
    expect_style_value(case, 'Choose color', '#F59E0B')
    case.expect_state('Stroke 6', 'pressed')
    enter_width('9.5')
    case.key('enter')
    expect_style_value(case, 'Stroke · Custom', '10 px')
    case.expect('Stroke', 'entry', present=False)
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')
    exported = Image.open(io.BytesIO(base64.b64decode(case.desktop.call('clipboard', mime='image/png')))).convert('RGB')
    assert exported.getpixel((105, 30)) == (245, 158, 11)
    # Count covered samples across the stroke, including the antialiased subpixel edges.
    before = original.convert('RGB')
    coverage = sum(exported.getpixel((105, y)) != before.getpixel((105, y)) for y in range(18, 44))
    assert 9 <= coverage <= 11, coverage
    assert exported.getpixel((105, 37)) == original.convert('RGB').getpixel((105, 37))
    case.checkpoint('selection-style')

    enter_width('0')
    case.key('enter')
    case.expect('Stroke', 'entry')
    expect_style_value(case, 'Stroke · Custom', '10 px')
    case.key('escape')
    case.expect('Stroke', 'entry', present=False)
    expect_style_value(case, 'Stroke · Custom', '10 px')
    case.key('ctrl+z')
    expect_style_value(case, 'Stroke · Custom', '10 px')
    case.expect_state('Stroke 6', 'pressed')
    case.key('ctrl+shift+z')
    expect_style_value(case, 'Stroke · Custom', '10 px')

    case.key('b')
    case.expect('Tool style')
    case.expect('Blur Radius')
    expect_style_value(case, 'Blur Radius · Custom', '8 px')
    assert case.expect('Properties', 'heading')[0]['bounds'][1] == properties_y
    case.expect('Choose color', present=False)
    case.expect('Stroke · Custom', present=False)
    case.expect('Tool options', present=False)
    case.key('r')
    expect_style_value(case, 'Choose color', '#3B82F6')
    expect_style_value(case, 'Stroke · Custom', '3 px')
    case.activate('Stroke 2', 'toggle button')
    case.drag_image(target, (200, 50), (270, 110))
    case.key('ctrl+a')
    case.expect('2 selected')
    expect_style_value(case, 'Choose color', 'Mixed')
    expect_style_value(case, 'Stroke · Custom', '10 px')
    case.expect_state('Stroke 3', 'pressed', False)
    case.activate('Stroke 3', 'toggle button')
    case.expect_state('Stroke 3', 'pressed')
    expect_style_value(case, 'Stroke · Custom', '10 px')
    expect_style_value(case, 'Choose color', 'Mixed')


def test_I22_off_canvas_geometry_and_number_markers(case):
    original = case.sample_image('objects.png', (320, 200)).convert('RGB')
    case.launch('images', case.path('objects.png'))
    target = case.image_target(original)
    case.key('r')
    case.drag_image(target, (42, 30), (-30, 110))
    case.key('v')
    # Move the right edge back into the image, revealing the original left edge.
    case.drag_image(target, (42, 52), (112, 52))
    case.key('n')
    case.drag_image(target, (170, 65), (170, 65))
    case.drag_image(target, (230, 65), (230, 65))
    case.key('ctrl+z')
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')
    first = Image.open(io.BytesIO(base64.b64decode(case.desktop.call('clipboard', mime='image/png')))).convert('RGB')
    case.key('ctrl+shift+z')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    both = Image.open(io.BytesIO(case.desktop.read(case.path('objects.png')))).convert('RGB')
    assert first.getpixel((40, 65)) != original.getpixel((40, 65))
    assert first.getpixel((70, 65)) == original.getpixel((70, 65))
    assert first.getpixel((112, 65)) != original.getpixel((112, 65))
    assert first.crop((214, 49, 246, 81)).tobytes() == original.crop((214, 49, 246, 81)).tobytes()
    assert first.getpixel((170, 53)) == both.getpixel((230, 53)) == (239, 68, 68)
    glyph_one = both.crop((164, 58, 176, 72))
    glyph_two = both.crop((224, 58, 236, 72))
    assert ImageChops.difference(glyph_one, glyph_two).getbbox()
    case.checkpoint('number-markers')


def test_I23_text_font_changes_exported_glyphs(case):
    original = case.sample_image('font.png', (320, 200)).convert('RGB')
    case.launch('images', case.path('font.png'))
    target = case.image_target(original)
    case.key('t')
    custom = 'Font Size · Custom'
    case.activate(custom, 'toggle button')
    case.expect_entry()
    case.type('20')
    case.key('enter')
    case.expect('Font Size', 'entry', present=False)
    case.expect_state(custom, 'pressed')
    case.expect_state('Font Size 20', 'pressed', False)
    case.activate('Font Size 30', 'toggle button')
    case.expect_state('Font Size 30', 'pressed')
    expect_style_value(case, custom, '20 px')
    case.activate('Font Size 14', 'toggle button')
    expect_style_value(case, custom, '20 px')
    case.activate('Font Size 20', 'toggle button')
    case.expect_state('Font Size 20', 'pressed')
    case.expect_state(custom, 'pressed', False)
    case.activate(custom, 'toggle button')
    case.expect_entry()
    case.key('enter')
    case.expect('Font Size', 'entry', present=False)
    case.expect_state(custom, 'pressed')
    case.desktop.pointer(target['x'] + 65, target['y'] + 50, target['screen'], True)
    case.desktop.pointer(target['x'] + 65, target['y'] + 50, target['screen'], False)
    case.expect_entry()
    case.type('iiii WWW')
    case.activate('Add Text', 'button')
    case.expect('1 selected')
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')
    before = Image.open(io.BytesIO(base64.b64decode(case.desktop.call('clipboard', mime='image/png')))).convert('RGB')
    case.key('v')
    case.activate('Font family', 'button')
    case.expect_state('Search fonts', 'focused')
    case.type('Mono')

    def mono_font_options():
        items = [
            n for n in case.tree()
            if n['role'] == 'list item' and 'showing' in n['states'] and n['name']
        ]
        return items if items and all('mono' in n['name'].lower() for n in items) else []

    chosen_font = eventually(mono_font_options, bool, 'filtered monospace font options')[0]['name']
    case.key('enter')
    case.expect('Search fonts', present=False)
    expect_style_value(case, 'Font family', chosen_font)
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    after = Image.open(io.BytesIO(case.desktop.read(case.path('font.png')))).convert('RGB')
    assert ImageChops.difference(before, original).getbbox()
    assert ImageChops.difference(after, original).getbbox()
    glyph_changes = ImageChops.difference(after, before).getbbox()
    assert glyph_changes and glyph_changes[0] >= 65 and 30 <= glyph_changes[1] < 50 < glyph_changes[3] <= 75
    case.checkpoint('font-family')


def test_I24_menu_opens_folder_as_gallery(case):
    case.sample_image('photo10.png')
    case.sample_image('photo2.png')
    case.launch('images', case.path('photo10.png'))
    case.expect('photo10.png', 'image')
    case.activate('Application Menu')
    case.activate('Open Folder')
    case.expect_external_dialog()
    case.key('enter')
    case.expect('photo2.png', 'image')
    case.key('right')
    case.expect('photo10.png', 'image')


def test_I25_number_marker_size_follows_presets_input_and_resize(case):
    original = case.sample_image('markers.png', (320, 200)).convert('RGB')
    case.launch('images', case.path('markers.png'))
    target = case.image_target(original)
    case.key('n')
    custom = 'Diameter · Custom'
    expect_style_value(case, custom, '32 px')
    case.activate('Diameter 48', 'toggle button')
    case.drag_image(target, (80, 75), (80, 75))
    case.expect_state('Diameter 48', 'pressed')
    expect_style_value(case, custom, '32 px')

    def set_diameter(value):
        case.activate(custom, 'toggle button')
        case.expect_state('Diameter', 'focused')
        case.type(value)
        case.key('enter')
        case.expect('Diameter', 'entry', present=False)
        expect_style_value(case, custom, f'{value} px')

    set_diameter('36')
    case.drag_image(target, (205, 75), (205, 75))
    expect_style_value(case, custom, '36 px')
    case.activate('Diameter 24', 'toggle button')
    case.key('ctrl+a')
    expect_style_value(case, custom, '32 px')
    case.expect_state('Diameter 24', 'pressed', False)
    set_diameter('40')
    expect_style_value(case, custom, '40 px')
    case.key('ctrl+z')
    expect_style_value(case, custom, '40 px')
    case.expect_state(custom, 'pressed', False)
    case.key('ctrl+shift+z')
    expect_style_value(case, custom, '40 px')

    case.key('v')
    case.drag_image(target, (20, 20), (20, 20))
    case.drag_image(target, (80, 75), (80, 75))
    case.expect('1 selected')
    case.drag_image(target, (100, 95), (120, 115))
    expect_style_value(case, custom, '60 px')
    case.checkpoint('marker-size')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    saved = Image.open(io.BytesIO(case.desktop.read(case.path('markers.png')))).convert('RGB')
    changed = ImageChops.difference(saved, original)
    left = changed.crop((0, 0, 160, 200)).getbbox()
    right = changed.crop((160, 0, 320, 200)).getbbox()
    assert left and 59 <= left[2] - left[0] <= 61 and 59 <= left[3] - left[1] <= 61
    assert right and 39 <= right[2] - right[0] <= 41 and 39 <= right[3] - right[1] <= 41

def test_I26_drawing_over_objects_creates_new_annotations(case):
    original = case.sample_image('overlap.png', (320, 200)).convert('RGB')
    case.launch('images', case.path('overlap.png'))
    target = case.image_target(original)
    case.key('r')
    case.drag_image(target, (50, 40), (140, 110))
    # Start at the selected rectangle's corner while the drawing tool remains active.
    case.drag_image(target, (140, 40), (245, 135))
    case.key('ctrl+a')
    case.expect('2 selected')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    saved = Image.open(io.BytesIO(case.desktop.read(case.path('overlap.png')))).convert('RGB')
    assert saved.getpixel((50, 75)) == saved.getpixel((245, 85)) == (239, 68, 68)
    assert saved.getpixel((90, 75)) == original.getpixel((90, 75))


def test_I27_settings_layout_matches_files(case):
    def bounds(name, role):
        # Native window decorations can offset the whole client by one pixel.
        left, top, _, _ = case.expect('Settings', 'landmark')[0]['bounds']
        x, y, width, height = case.expect(name, role)[0]['bounds']
        return x - left, y - top, width, height

    def maximize():
        if any(n['name'] == 'Maximize window' and 'showing' in n['states'] for n in case.tree()):
            case.activate('Maximize window', 'button')
        case.expect('Restore window', 'button')

    def appearance_controls():
        # Files includes an extra Icon theme row that can trigger a vertical scrollbar on 768px
        # displays, so compare right-edge inset relative to the page heading and exact control sizes.
        hx, hy, hw, hh = bounds('Appearance', 'heading')
        right = hx + hw

        def aligned(name, role):
            x, y, w, h = bounds(name, role)
            return right - (x + w), y, w, h

        def sized(name, role):
            x, _, w, h = bounds(name, role)
            return right - (x + w), w, h

        return {
            'sidebar': bounds('Settings', 'landmark'),
            'heading': (hx, hy, hh),
            'source': aligned('Theme source', 'combo box'),
            'mode': aligned('Color mode', 'combo box'),
            'corners': sized('Rounded window corners', 'toggle button'),
            'opacity': sized('Main background opacity', 'slider'),
        }

    case.sample_image('layout.png')
    case.launch('files', case.work)
    maximize()
    case.key('ctrl+comma')
    files_first = bounds('General', 'button')
    files_heading = bounds('General', 'heading')
    case.checkpoint('files-general')
    case.activate('Appearance', 'button')
    files = appearance_controls()
    case.checkpoint('files-appearance')
    case.quit()

    case.launch('images', case.path('layout.png'))
    maximize()
    case.key('ctrl+comma')
    assert bounds('Appearance', 'button') == files_first
    assert appearance_controls() == files
    case.checkpoint('images-appearance')
    case.activate('Export & Privacy', 'button')
    assert bounds('Export & Privacy', 'heading')[:2] == files_heading[:2]
    case.checkpoint('images-export')


def test_I28_brush_freehand_stroke_and_style(case):
    original = case.sample_image('brush.png', (320, 200))
    case.launch('images', case.path('brush.png'))
    case.expect('brush.png', 'image')
    target = case.image_target(original)
    case.key('p')
    case.expect_state('Brush', 'pressed')
    expect_style_value(case, 'Stroke · Custom', '3 px')
    case.activate('#22C55E', 'toggle button')
    case.activate('Stroke 6', 'toggle button')
    case.activate('Copy Image', focus=True)
    case.expect_state('Copy Image', 'focused')
    x, y = target['x'], target['y']
    path = [(40, 40), (70, 95), (120, 140), (185, 105), (240, 55)]
    case.desktop.pointer(x + path[0][0], y + path[0][1], target['screen'])
    case.desktop.pointer(x + path[0][0], y + path[0][1], target['screen'], True)
    case.expect_state('brush.png', 'focused')
    for px, py in path[1:]:
        case.desktop.pointer(x + px, y + py, target['screen'])
    case.desktop.pointer(x + path[-1][0], y + path[-1][1], target['screen'], False)
    case.expect('1 selected')
    case.checkpoint('brush-stroke')
    # Single click without dragging stamps a round brush dot.
    case.desktop.pointer(x + 275, y + 155, target['screen'])
    case.desktop.pointer(x + 275, y + 155, target['screen'], True)
    case.desktop.pointer(x + 275, y + 155, target['screen'], False)
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')
    with case.step('Verify clipboard contains both freehand stroke and click dot'):
        copied = Image.open(io.BytesIO(base64.b64decode(
            case.desktop.call('clipboard', mime='image/png')))).convert('RGB')
        changes = ImageChops.difference(copied, original.convert('RGB'))
        assert copied.getpixel((40, 40)) == (34, 197, 94)
        assert copied.getpixel((240, 55)) == (34, 197, 94)
        assert copied.getpixel((275, 155)) == (34, 197, 94)
        assert changes.crop((110, 120, 130, 145)).getbbox() is not None
        assert changes.crop((130, 30, 160, 55)).getbbox() is None
    case.key('ctrl+z')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    with case.step('Verify undo removed only the dot before save'):
        saved = Image.open(io.BytesIO(case.desktop.read(case.path('brush.png')))).convert('RGB')
        assert saved.getpixel((275, 155)) == original.convert('RGB').getpixel((275, 155))
        assert saved.getpixel((40, 40)) == (34, 197, 94)
        assert saved.getpixel((240, 55)) == (34, 197, 94)


def test_I29_file_uri_launch_with_spaces_and_unicode(case):
    first = case.sample_image('hello world.png', (90, 54))
    second = case.sample_image('中文 照片 #1.png', (70, 60))
    first_uri = 'file://' + quote(case.path('hello world.png'), safe='/')
    case.launch('images', first_uri)
    case.expect('hello world.png', 'image')
    case.expect(contains='90 × 54')
    case.expect('中文 照片 #1.png', 'button')
    case.expect_image('hello world.png', first)
    case.quit()

    second_uri = 'file:' + quote(case.path('中文 照片 #1.png'), safe='/')
    case.launch('images', second_uri)
    case.expect('中文 照片 #1.png', 'image')
    case.expect(contains='70 × 60')
    case.expect_image('中文 照片 #1.png', second)


def test_I30_directory_watch_live_updates_and_external_banners(case):
    case.sample_image('01-watch.png', (80, 48))
    case.sample_image('02-keep.png', (60, 40))
    case.launch('images', case.path('01-watch.png'))
    case.expect('01-watch.png', 'image')
    case.expect(contains='80 × 48')

    case.sample_image('03-added.png', (90, 50))
    case.expect('03-added.png', 'button')

    updated = case.sample_image('01-watch.png', (104, 64))
    case.expect('This image changed on disk.')
    case.activate('Reload', 'button')
    case.expect(contains='104 × 64')
    case.expect('This image changed on disk.', present=False)
    case.expect_image('01-watch.png', updated)

    case.desktop.call('unlink', path=case.path('01-watch.png'))
    case.expect('This file was removed from disk; save a copy to keep it.')
    case.checkpoint('watch-deleted-banner')

    case.activate('03-added.png', 'button')
    case.expect('03-added.png', 'image')
    case.expect(contains='90 × 50')


def test_I32_resize_dialog_aspect_lock_undo_and_save(case):
    case.sample_image('resize.png', (160, 100))
    case.launch('images', case.path('resize.png'))
    case.expect('resize.png', 'image')
    case.expect(contains='160 × 100')

    case.activate('Resize Image', 'button')
    case.expect('160 × 100 px')
    case.fill_entry('Scale', '50')
    case.expect('160 × 100 → 80 × 50 px')

    case.activate('Lock aspect ratio', 'toggle button')
    case.expect_state('Lock aspect ratio', 'pressed', False)
    case.fill_entry('Height', '75')
    case.expect('160 × 100 → 80 × 75 px')
    case.checkpoint('resize-dialog')
    case.activate('Resize', 'button')
    case.expect('Resize', 'button', present=False)
    case.expect(contains='80 × 75')

    case.key('ctrl+z')
    case.expect(contains='160 × 100')
    case.key('ctrl+shift+z')
    case.expect(contains='80 × 75')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    with case.step('Verify resized dimensions on disk with Pillow'):
        saved = Image.open(io.BytesIO(case.desktop.read(case.path('resize.png'))))
        assert saved.size == (80, 75)


def test_I33_crop_aspect_numeric_bounds_and_copy_region(case):
    original = case.coordinate_image('crop-exact.png')
    case.launch('images', case.path('crop-exact.png'))
    case.expect('crop-exact.png', 'image')

    case.key('c')
    case.expect('Aspect ratio')
    case.activate('1:1', 'toggle button')
    case.expect_state('1:1', 'pressed')
    case.expect('Apply Crop', 'button')
    case.expect('Copy Region', 'button')

    case.activate('Free', 'toggle button')
    case.fill_entry('X', '50')
    case.fill_entry('Y', '40')
    case.fill_entry('W', '120')
    case.fill_entry('H', '80')
    case.activate('Apply crop bounds', 'button')

    expected = original.crop((50, 40, 170, 120))
    case.activate('Copy Region', 'button')
    case.expect('Copied selected region to clipboard')
    with case.step('Verify copied crop region matches exact pixels without modifying document'):
        encoded = case.desktop.call('clipboard', mime='image/png')
        copied = Image.open(io.BytesIO(base64.b64decode(encoded))).convert('RGBA')
        assert copied.size == (120, 80)
        assert copied.tobytes() == expected.tobytes()
    assert case.image_dimensions() == (320, 200)

    case.activate('Apply Crop', 'button')
    case.expect('Apply Crop', 'button', present=False)
    assert case.image_dimensions() == (120, 80)
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    case.expect_image('crop-exact.png', expected)


def test_I34_eyedropper_samples_canvas_color_and_updates_tool(case):
    original = case.sample_image('eyedropper.png', (320, 200))
    case.launch('images', case.path('eyedropper.png'))
    case.expect('eyedropper.png', 'image')
    target = case.image_target(original)

    case.key('e')
    case.expect_state('Eyedropper', 'pressed')
    x, y = target['x'] + 40, target['y'] + 40
    case.desktop.pointer(x, y, target['screen'])
    case.desktop.pointer(x, y, target['screen'], True)
    case.desktop.pointer(x, y, target['screen'], False)
    case.expect('Picked and copied #285AE0', role='notification')
    with case.step('Verify sampled hex color in guest Wayland clipboard'):
        assert case.clipboard_text() == '#285AE0'

    case.key('r')
    expect_style_value(case, 'Choose color', '#285AE0')
    case.drag_image(target, (150, 40), (260, 140))
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')
    with case.step('Verify drawn rectangle uses the sampled color'):
        encoded = case.desktop.call('clipboard', mime='image/png')
        copied = Image.open(io.BytesIO(base64.b64decode(encoded))).convert('RGB')
        assert copied.getpixel((205, 40)) == (0x28, 0x5A, 0xE0)


def test_I35_highlighter_and_spotlight_render_and_export(case):
    original = case.sample_image('effects.png', (320, 200)).convert('RGB')
    case.launch('images', case.path('effects.png'))
    case.expect('effects.png', 'image')
    target = case.image_target(original)

    case.key('k')
    case.expect_state('Highlighter', 'pressed')
    case.activate('#22C55E', 'toggle button')
    case.drag_image(target, (130, 35), (270, 35))

    case.key('s')
    case.expect_state('Spotlight', 'pressed')
    case.activate('Cutout · Rect', 'toggle button')
    case.activate('Dim · Dark', 'toggle button')
    case.drag_image(target, (140, 90), (260, 170))
    case.checkpoint('highlighter-spotlight')

    case.key('ctrl+z')
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')
    with case.step('Verify undoing spotlight restores un-dimmed background while keeping translucent highlighter'):
        copied = Image.open(io.BytesIO(base64.b64decode(
            case.desktop.call('clipboard', mime='image/png')))).convert('RGB')
        assert copied.getpixel((20, 20)) == original.getpixel((20, 20))
        orig_orange = original.getpixel((200, 35))
        blended = copied.getpixel((200, 35))
        assert blended != orig_orange
        assert blended != (34, 197, 94)
        assert blended[0] < orig_orange[0] - 60
        assert blended[1] >= orig_orange[1] - 20

    case.key('ctrl+shift+z')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    with case.step('Verify redone spotlight dims outside cutout, preserves cutout, and highlighter multiply-blends'):
        saved = Image.open(io.BytesIO(case.desktop.read(case.path('effects.png')))).convert('RGB')
        assert saved.getpixel((200, 130)) == original.getpixel((200, 130))
        orig_blue = original.getpixel((20, 20))
        dim_blue = saved.getpixel((20, 20))
        assert 20 < dim_blue[2] < orig_blue[2] // 2
        dim_orange = saved.getpixel((200, 65))
        highlighted = saved.getpixel((200, 35))
        # Green highlighter uses multiply blend, absorbing red while preserving green.
        assert highlighted[0] < dim_orange[0] - 15
        assert abs(highlighted[1] - dim_orange[1]) <= 4


def test_I36_shape_fills_dashes_text_backdrop_duplicate_and_zorder(case):
    original = case.sample_image('shapes.png', (320, 200)).convert('RGB')
    case.launch('images', case.path('shapes.png'))
    case.expect('shapes.png', 'image')
    target = case.image_target(original)

    case.key('r')
    case.activate('#22C55E', 'toggle button')
    case.activate('Fill · Solid', 'toggle button')
    case.drag_image(target, (30, 30), (110, 90))
    case.key('ctrl+d')
    case.expect('1 selected')
    case.key('v')
    case.expect('Object style', 'heading')
    case.activate('#3B82F6', 'toggle button')

    def clipboard_image():
        case.key('ctrl+c')
        case.expect('Copied image to clipboard')
        return Image.open(io.BytesIO(base64.b64decode(
            case.desktop.call('clipboard', mime='image/png')))).convert('RGB')

    front_blue = clipboard_image()
    assert front_blue.getpixel((80, 65)) == (59, 130, 246)
    assert front_blue.getpixel((36, 36)) == (34, 197, 94)

    case.key('bracket_left')
    back_blue = clipboard_image()
    assert back_blue.getpixel((80, 65)) == (34, 197, 94)
    assert back_blue.getpixel((118, 98)) == (59, 130, 246)

    case.key('bracket_right')

    case.key('o')
    case.activate('#EF4444', 'toggle button')
    case.activate('Fill · Tint', 'toggle button')
    case.activate('Line · Dash', 'toggle button')
    case.drag_image(target, (175, 25), (295, 105))

    case.key('a')
    case.drag_image(target, (30, 155), (140, 155))

    case.key('t')
    case.activate('Backdrop · Pill', 'toggle button')
    tx, ty = target['x'] + 180, target['y'] + 145
    case.desktop.pointer(tx, ty, target['screen'], True)
    case.desktop.pointer(tx, ty, target['screen'], False)
    case.expect_entry()
    case.type('PILL')
    case.activate('Add Text', 'button')
    case.checkpoint('shapes-styles-zorder')

    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    with case.step('Verify solid z-order, translucent ellipse tint, arrow, and text pill'):
        saved = Image.open(io.BytesIO(case.desktop.read(case.path('shapes.png')))).convert('RGB')
        assert saved.getpixel((80, 65)) == (59, 130, 246)
        assert saved.getpixel((36, 36)) == (34, 197, 94)
        tint_center = saved.getpixel((235, 65))
        assert tint_center != original.getpixel((235, 65))
        assert tint_center != (239, 68, 68)
        changes = ImageChops.difference(saved, original)
        assert changes.crop((40, 145, 135, 165)).getbbox() is not None
        assert changes.crop((175, 135, 255, 180)).getbbox() is not None


def test_I37_number_marker_manual_sequence_and_reset(case):
    original = case.sample_image('seq.png', (320, 200)).convert('RGB')
    case.launch('images', case.path('seq.png'))
    case.expect('seq.png', 'image')
    target = case.image_target(original)

    case.key('n')
    case.activate('Increase number', 'button')
    case.activate('Increase number', 'button')
    case.expect('Reset auto numbering', 'button')
    case.drag_image(target, (85, 95), (85, 95))
    case.drag_image(target, (185, 95), (185, 95))

    case.activate('Reset auto numbering', 'button')
    case.expect('Reset auto numbering', 'button', present=False)

    case.key('v')
    case.drag_image(target, (20, 20), (20, 20))
    case.drag_image(target, (85, 95), (85, 95))
    case.expect('1 selected')
    case.expect('Number', 'label')
    case.activate('Increase number', 'button')
    case.key('ctrl+z')

    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    with case.step('Verify both manually sequenced markers exported with distinct glyphs'):
        saved = Image.open(io.BytesIO(case.desktop.read(case.path('seq.png')))).convert('RGB')
        first_glyph = saved.crop((79, 88, 91, 102))
        second_glyph = saved.crop((179, 88, 191, 102))
        assert ImageChops.difference(first_glyph, original.crop((79, 88, 91, 102))).getbbox()
        assert ImageChops.difference(second_glyph, original.crop((179, 88, 191, 102))).getbbox()
        assert ImageChops.difference(first_glyph, second_glyph).getbbox()


def test_I38_interactive_export_dialog_format_resize_and_exif_strip(case):
    original = case.sample_image('export-src.png', (200, 120))
    exif = Image.Exif()
    exif[315] = 'Photographer'
    exif[305] = 'Workstation'
    exif[271] = 'CameraCorp'
    payload = io.BytesIO()
    original.save(payload, format='PNG', exif=exif)
    case.write('export-src.png', payload.getvalue())

    case.launch('images', case.path('export-src.png'))
    case.expect('export-src.png', 'image')
    case.expect(contains='200 × 120')

    case.key('ctrl+shift+s')
    case.expect('Export Image')
    case.expect('Calculating…', present=False)
    case.activate('Format', 'combo box')
    case.activate('JPEG — Lossy')
    case.expect('Quality', 'slider')
    case.fill_entry('Scale', '50')
    case.expect('JPEG · 200 × 120 → 100 × 60 px')
    case.activate('Strip EXIF metadata', 'toggle button')
    case.expect_state('Strip EXIF metadata', 'pressed')
    case.expect('Calculating…', present=False)
    case.checkpoint('export-dialog')

    case.activate('Export…', 'button')
    case.expect_external_dialog(contains='export-src.png')
    case.key('enter')
    case.expect(contains='Saved ', role='notification')
    case.expect_file('export-src.jpg')

    with case.step('Verify exported JPEG format, resized dimensions, stripped EXIF, and intact source'):
        exported = Image.open(io.BytesIO(case.desktop.read(case.path('export-src.jpg'))))
        assert exported.format == 'JPEG'
        assert exported.size == (100, 60)
        exported_exif = exported.getexif()
        assert 315 not in exported_exif and 305 not in exported_exif and 271 not in exported_exif

        source = Image.open(io.BytesIO(case.desktop.read(case.path('export-src.png'))))
        assert source.size == (200, 120)
        assert source.getexif().get(315) == 'Photographer'


def test_I39_trash_image_and_open_from_clipboard(case):
    case.sample_image('01-trash.png', (80, 48))
    case.sample_image('02-remain.png', (60, 90))
    case.launch('images', case.path('01-trash.png'))
    case.expect('01-trash.png', 'image')

    case.key('ctrl+delete')
    case.expect('Cancel', 'button')
    case.key('escape')
    case.expect('Cancel', 'button', present=False)
    case.expect_file('01-trash.png', exists=True)

    case.key('ctrl+delete')
    case.expect('Cancel', 'button')
    case.activate('Move to Trash', 'button')
    case.expect('02-remain.png', 'image')
    case.expect_file('01-trash.png', exists=False)
    with case.step('Verify trashed image moved into isolated Trash'):
        manifest = case.desktop.call('files', root=case.root + '/data/Trash')
        assert any('01-trash.png' in path for path in manifest), manifest
    case.quit()

    clip = case.sample_image('clip-source.png', (110, 70))
    case.set_clipboard_image('clip-source.png')
    case.launch('images')
    case.activate('Open from Clipboard', 'button')
    case.expect(contains='110 × 70')
    case.key('ctrl+c')
    case.expect('Copied image to clipboard')
    with case.step('Verify clipboard-opened image preserves exact RGBA pixels'):
        copied = Image.open(io.BytesIO(base64.b64decode(
            case.desktop.call('clipboard', mime='image/png')))).convert('RGBA')
        assert copied.size == clip.size
        assert copied.tobytes() == clip.tobytes()


def test_I40_metadata_editor_modal_lossless_save_and_xmp_preservation(case):
    # Create a PNG carrying an XMP iTXt chunk + GPS altitude/date EXIF subtags.
    original = case.sample_image('meta-edit.png', (100, 64))
    xmp_src = case.sample_image('xmp-keep.png', (100, 64))

    def inject_png_xmp(raw_png: bytes, marker: bytes) -> bytes:
        import struct
        import zlib
        chunk_data = b'XML:com.adobe.xmp\x00\x00\x00\x00\x00<x:xmpmeta>' + marker + b'</x:xmpmeta>'
        chunk = (
            struct.pack('>I', len(chunk_data))
            + b'iTXt'
            + chunk_data
            + struct.pack('>I', zlib.crc32(b'iTXt' + chunk_data) & 0xFFFFFFFF)
        )
        return raw_png[:-12] + chunk + raw_png[-12:]

    xmp_bytes = inject_png_xmp(case.desktop.read(case.path('xmp-keep.png')), b'E2E_KEEP_XMP')
    case.write('xmp-keep.png', xmp_bytes)

    case.launch('images', case.path('meta-edit.png'))
    case.expect('meta-edit.png', 'image')
    case.activate('Edit Metadata…', 'button')
    case.expect('Edit Metadata')
    case.fill_entry('Title', 'Harbor Dusk')
    case.fill_entry('Artist', 'GDS QA')
    case.fill_entry('Copyright', 'CC-BY-4.0')
    case.activate('4 stars', 'toggle button')
    case.fill_entry('Captured', '2026:12:15 18:30:00')
    case.fill_entry('Latitude', '31.2304')
    case.fill_entry('Longitude', '121.4737')
    case.checkpoint('metadata-dialog')
    case.activate('Apply', 'button')
    case.expect('Edit Metadata', present=False)
    case.expect('Harbor Dusk')
    case.expect('GDS QA')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')

    with case.step('Verify lossless pixels and roundtripped EXIF/PNG metadata'):
        saved_raw = case.desktop.read(case.path('meta-edit.png'))
        saved = Image.open(io.BytesIO(saved_raw))
        assert saved.convert('RGBA').tobytes() == original.convert('RGBA').tobytes()
        exif = saved.getexif()
        assert exif.get(315) == 'GDS QA'
        assert exif.get(33432) == 'CC-BY-4.0'
        assert exif.get(18246) == 4
        assert saved.info.get('Title') == 'Harbor Dusk'
        assert b'2026:12:15 18:30:00' in saved_raw
    case.quit()

    # Reopen untouched PNG with XMP and save without metadata edits: XMP chunk survives.
    case.launch('images', case.path('xmp-keep.png'))
    case.expect('xmp-keep.png', 'image')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    with case.step('Verify XMP chunk survives unedited lossless save'):
        saved_xmp = case.desktop.read(case.path('xmp-keep.png'))
        assert b'E2E_KEEP_XMP' in saved_xmp
        assert Image.open(io.BytesIO(saved_xmp)).convert('RGBA').tobytes() == xmp_src.convert('RGBA').tobytes()


def test_I41_cli_output_saves_without_overwriting_local_source(case):
    original = case.sample_image('local-src.png', (90, 60))
    case.launch('images', '--output', case.path('cli-out.png'), case.path('local-src.png'))
    case.expect('local-src.png', 'image')
    case.key('ctrl+r')
    case.expect(contains='60 × 90')
    case.key('ctrl+s')
    case.expect(contains='Saved ', role='notification')
    case.expect_image('cli-out.png', original.transpose(Image.Transpose.ROTATE_270))
    case.expect_image('local-src.png', original)


def test_I42_help_shortcuts_fullscreen_and_quit_confirm_copy(case):
    case.sample_image('01-first.png', (80, 48))
    case.sample_image('02-second.png', (60, 90))
    case.launch('images', case.path('01-first.png'))
    case.expect('01-first.png', 'image')

    # F1 opens Keyboard Shortcuts Help view; Esc returns to workspace.
    case.key('f1')
    case.expect('Back', 'button')
    case.expect('Application', 'heading')
    case.expect('File & Metadata', 'heading')
    case.checkpoint('help-shortcuts')
    case.key('escape')
    case.expect('01-first.png', 'image')

    # F11 toggles fullscreen and Esc exits cleanly while keeping app responsive.
    case.key('f11')
    case.key('escape')
    case.expect('01-first.png', 'image')

    # Dirty document shows distinct quit confirmation vs switch-image confirmation copy.
    case.key('ctrl+r')
    case.expect(contains='48 × 80')
    case.key('ctrl+q')
    case.expect('Discard unsaved changes and close?')
    case.activate('Keep Editing', 'button')
    case.expect('Discard unsaved changes and close?', present=False)

    case.key('right')
    case.expect('Discard unsaved changes and switch image?')
    case.activate('Discard', 'button')
    case.expect('02-second.png', 'image')
