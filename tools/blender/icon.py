"""Render Heartkelp's icon with Blender: kelp in bloom, with a green heart
at its centre.

    blender --background --factory-startup --python tools/blender/icon.py -- [--draft] [--only plain|tile] [--out DIR]

Writes heartkelp.png (the plant alone, on a transparent background) and
heartkelp-tile.png (the same growing out of a tile of frosted glass that
is too small for it) at 1024 px; `tools/blender/icon_sizes.py` cuts the
smaller sizes from the first.

The idea: the kelp is the plant and the heart is its fruit. Limp fronds
grow from one knot, stand up behind the heart, arch over and droop to
either side of it and curl at their tips; the heart sits in the middle of
them like the bud in a flower, and wiry roots hang below. Everything is
built here, in code.
"""

import math
import os
import random
import sys

import bmesh
import bpy
import numpy as np
from mathutils import Quaternion, Vector

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from kit import (  # noqa: E402
    TAU, area_light, ball_data, bump, camera, color_ramp, coordinate, empty, finish, glow, gradient, instance, material,
    math_node, mesh_object, mix_color, principled, remap, reset, see_through, smooth_path, srgb, translucent, tree_of, tubes,
    world,
)


# --- The heart ----------------------------------------------------------------

def pod_outline(count=2048, size=1.0, apart=0.62, depth=1.95):
    """The heart's outline, anticlockwise from the notch, about `size` wide.

    Two round lobes, their middles `apart` (in lobe radii) either side of
    the centre line: close enough that they run into each other and meet
    in a shallow V, not a deep cleft. Below them full cheeks come down to
    a soft point, `depth` radii under the middles of the lobes.
    """
    notch = math.sqrt(1.0 - apart * apart)
    start, stop = math.atan2(notch, -apart), math.radians(-32.0)
    over = count // 4
    half = [(apart + math.cos(a), math.sin(a)) for a in (start + (stop - start) * i / over for i in range(over + 1))]
    # From the side of the lobe down to the point: one curve, leaving along
    # the circle and arriving at the point from well out to the side, so
    # the two cheeks meet in a blunt tip.
    p0 = Vector(half[-1])
    p1 = p0 + Vector((math.sin(stop), -math.cos(stop))) * 0.95
    p3 = Vector((0.0, -depth))
    p2 = p3 - Vector((-0.80, -0.60)) * 0.62
    for i in range(1, over + 1):
        u = i / over
        half.append(tuple((1 - u) ** 3 * p0 + 3 * (1 - u) ** 2 * u * p1 + 3 * (1 - u) * u * u * p2 + u ** 3 * p3))
    points = [Vector((-x, y)) for x, y in half] + [Vector((x, y)) for x, y in reversed(half[1:-1])]
    # Take the edge off the notch (a little) and off the point (more).
    total = len(points)
    for centre, reach, passes in ((0, total // 90, 40), (len(half) - 1, total // 40, 120)):
        for _ in range(passes):
            for k in range(-reach, reach + 1):
                i = (centre + k) % total
                points[i] = points[i] * 0.5 + (points[i - 1] + points[(i + 1) % total]) * 0.25
    scale = 1.07 * size / (2.0 * (apart + 1.0))
    middle = (1.0 - depth) / 2.0
    return [(p.x * scale, (p.y - middle) * scale) for p in points]


def heart(mat, size=1.0, front=0.34, back=0.24, around=192, rings=30):
    """A plump heart standing in the XZ plane, facing -Y.

    Built as a height over its outline (`pod_outline`): rounded at the
    rim, and swelling inside it the way an inflated membrane does, so the
    two lobes come out round and only a gentle dip runs down from the
    notch.
    """
    # Walk the outline in equal steps, so the mesh has no slivers; the
    # notch and the point, the two ends of the seam, stay exact.
    raw = np.array(pod_outline(2048, size))
    closed = np.vstack([raw, raw[:1]])
    travelled = np.concatenate([[0.0], np.cumsum(np.linalg.norm(np.diff(closed, axis=0), axis=1))])
    steps = np.linspace(0.0, travelled[-1], around, endpoint=False)
    outline = np.stack([np.interp(steps, travelled, closed[:, 0]), np.interp(steps, travelled, closed[:, 1])], axis=1)
    a, b = outline, np.roll(outline, -1, axis=0)
    # Points on rays from the middle to the outline, denser towards the rim.
    rho = 1.0 - (1.0 - np.linspace(0.0, 1.0, rings + 1)) ** 1.7
    points = (rho[:, None, None] * outline[None, :, :]).reshape(-1, 2)

    # Distance from every point to the left and to the right half of the
    # outline.
    ab = b - a
    t = np.clip(((points[:, None, :] - a[None]) * ab[None]).sum(-1) / (ab * ab).sum(-1)[None], 0.0, 1.0)
    nearest = a[None] + t[..., None] * ab[None]
    dist = np.linalg.norm(points[:, None, :] - nearest, axis=-1)
    middle = (a[:, 0] + b[:, 0]) / 2.0
    to_left = dist[:, middle <= 0.0].min(-1)
    to_right = dist[:, middle >= 0.0].min(-1)
    # Where the two are equal the plain minimum has a crease: a keel down
    # the middle of the heart. A smooth minimum rounds it off, and changes
    # nothing anywhere else, so the rim keeps its shape.
    blend = 0.22 * size
    h = np.maximum(blend - np.abs(to_left - to_right), 0.0) / blend
    nearest_side = np.maximum(np.minimum(to_left, to_right) - h * h * blend * 0.25, 0.0)

    # Two things shape the front. Near the rim, a quarter circle in
    # profile: straight up from the edge, level a little way in.
    lip = 0.15 * size
    u = np.clip(nearest_side / lip, 0.0, 1.0)
    rim = np.sqrt(1.0 - (1.0 - u) ** 2)

    # Further in, a membrane: the shape a sheet takes when it is pinned
    # along the outline and blown up from behind (the solution of
    # laplacian(h) = -1 with h = 0 on the outline). It is smooth everywhere,
    # highest over the two lobes, with a gentle saddle below the notch,
    # where thickness measured any simpler way leaves a crease.
    cells = 220
    xs = np.linspace(-0.62 * size, 0.62 * size, cells)
    zs = np.linspace(-0.56 * size, 0.56 * size, cells)
    gx, gz = np.meshgrid(xs, zs)
    inside = np.zeros(gx.shape, dtype=bool)
    for (ax, az), (bx, bz) in zip(a, b):
        crosses = ((az > gz) != (bz > gz)) & (gx < (bx - ax) * (gz - az) / (bz - az + 1e-12) + ax)
        inside ^= crosses
    h = np.zeros(gx.shape)
    for _ in range(6000):
        h[1:-1, 1:-1] = 0.25 * (h[:-2, 1:-1] + h[2:, 1:-1] + h[1:-1, :-2] + h[1:-1, 2:] + 1.0)
        h[~inside] = 0.0
    h /= h.max()
    # Read the membrane at the mesh's points.
    fx = np.clip((points[:, 0] - xs[0]) / (xs[1] - xs[0]), 0.0, cells - 1.001)
    fz = np.clip((points[:, 1] - zs[0]) / (zs[1] - zs[0]), 0.0, cells - 1.001)
    ix, iz = fx.astype(int), fz.astype(int)
    tx, tz = fx - ix, fz - iz
    dome = (h[iz, ix] * (1 - tx) * (1 - tz) + h[iz, ix + 1] * tx * (1 - tz)
            + h[iz + 1, ix] * (1 - tx) * tz + h[iz + 1, ix + 1] * tx * tz)

    swell = (rim * (0.30 + 0.70 * np.sqrt(np.clip(dome, 0.0, 1.0)))).reshape(rings + 1, around)
    for _ in range(3):
        ringwise = np.roll(swell, 1, axis=1) + np.roll(swell, -1, axis=1)
        swell[1:-1] = 0.5 * swell[1:-1] + 0.125 * (ringwise[1:-1] + swell[:-2] + swell[2:])
        swell[0, :] = swell[1].mean()
        swell[-1, :] = 0.0

    verts, faces = [], []
    pts = points.reshape(rings + 1, around, 2)

    def side(depth, flip):
        # Ring 0 is the single middle point.
        centre = len(verts)
        verts.append((0.0, -depth * float(swell[0, 0]), 0.0))
        start = len(verts)
        for r in range(1, rings):
            for i in range(around):
                x, z = pts[r, i]
                verts.append((float(x), -depth * float(swell[r, i]), float(z)))
        return centre, start, flip

    rim_start = None
    shells = [side(front, False), side(-back, True)]
    rim_start = len(verts)
    for i in range(around):
        x, z = pts[rings, i]
        verts.append((float(x), 0.0, float(z)))

    for centre, start, flip in shells:
        def ring(r, i):
            return rim_start + i % around if r == rings else start + (r - 1) * around + i % around

        for i in range(around):
            tri = (centre, ring(1, i), ring(1, i + 1))
            faces.append(tri[::-1] if flip else tri)
            for r in range(1, rings):
                quad = (ring(r, i), ring(r + 1, i), ring(r + 1, i + 1), ring(r, i + 1))
                faces.append(quad[::-1] if flip else quad)

    obj = mesh_object("Heart", verts, faces, mat)
    smooth = obj.modifiers.new("Subdivision", "SUBSURF")
    smooth.levels = smooth.render_levels = 2
    return obj


# --- Kelp ---------------------------------------------------------------------

COLUMNS = 9


def frond(name, mats, azimuth, length, width, lean, droop, curl=0.0, twist=(0.0, 0.0), sway=0.0, origin=(0.0, 0.0, 0.0),
          rows=84, thickness=0.022, frill=0.035, frills=2.4, cup=0.16, seed=0.0):
    """One frond of the plant, growing from `origin`.

    A frond bends the way a real leaf does: only about its own width, in
    the upright plane it grows out in. `azimuth` (degrees) says which way
    that plane faces: 0 is towards the camera, 90 to the right, 180 away.
    It leaves the knot leaning `lean` degrees from upright, falls over by
    a further `droop` degrees along its length, and rolls up by `curl`
    radians at its tip (positive rolls under, negative flicks up). `twist`
    turns it about its own length, from twist[0] at the root to twist[1]
    at the tip, and `sway` lets it wander sideways.

    Across, it is a shallow gutter with a soft midrib and margins that
    undulate. `mats` is (upper side, underside).
    """
    psi = math.radians(azimuth)
    outward = Vector((math.sin(psi), -math.cos(psi), 0.0))
    level = Vector((math.cos(psi), math.sin(psi), 0.0))
    upright = Vector((0.0, 0.0, 1.0))
    verts, faces = [], []
    reach = rise = 0.0
    previous = math.radians(lean)
    for i in range(rows + 1):
        s = i / rows
        hook = max(0.0, (s - 0.62) / 0.38)
        angle = math.radians(lean) + math.radians(droop) * s ** 1.5 + curl * hook * hook
        if i:
            # Shorter steps through the roll, so it winds tight.
            step = (length / rows) * (1.0 - 0.5 * hook)
            mid = 0.5 * (angle + previous)
            reach += math.sin(mid) * step
            rise += math.cos(mid) * step
        previous = angle
        tangent = outward * math.sin(angle) + upright * math.cos(angle)
        # The upper side faces the middle of the plant while the frond
        # stands, and the sky once it has fallen over.
        face = upright * math.sin(angle) - outward * math.cos(angle)
        turn = twist[0] + (twist[1] - twist[0]) * s
        side = level * math.cos(turn) + face * math.sin(turn)
        over = tangent.cross(side).normalized()
        p = Vector(origin) + outward * reach + upright * rise + level * (sway * length * s * math.sin(TAU * 0.75 * s + seed))
        # A broad ribbon from the knot up, a long taper to a point.
        grown = min(1.0, s / 0.2)
        ending = max(0.0, (s - 0.48) / 0.52)
        w = width * (0.46 + 0.54 * grown * grown * (3.0 - 2.0 * grown)) * (1.0 - 0.95 * ending ** 1.6)
        swell = frill * min(1.0, s * 4.0) * (0.3 + 0.7 * w / width)
        for c in range(COLUMNS):
            v = -1.0 + 2.0 * c / (COLUMNS - 1)
            edge = abs(v)
            pace, shift = (1.0, 0.0) if v < 0.0 else (1.19, 2.3)
            wave = math.sin(TAU * frills * s * pace + seed + shift)
            ripple = math.sin(TAU * frills * 3.1 * s * pace + seed * 1.7 + 2.0 * v)
            lift = swell * (edge ** 2.0 * wave + 0.22 * edge ** 4.0 * ripple)
            rib = 0.05 * w * math.exp(-(v / 0.22) ** 2)
            gutter = cup * w * (v * v - 0.4)
            wide = w * (1.0 + 0.13 * edge * math.sin(TAU * frills * s * pace + seed + shift + 1.3) * min(1.0, s * 4.0))
            verts.append(p + side * (wide * v) + over * (lift + rib + gutter))
    for i in range(rows):
        for c in range(COLUMNS - 1):
            a0, b0 = i * COLUMNS + c, (i + 1) * COLUMNS + c
            faces.append((a0, b0, b0 + 1, a0 + 1))
    obj = mesh_object(name, verts, faces, mats)
    # For the materials to shade by: how far each point is from the margin
    # (0) towards the midrib (1), and from the root (0) to the tip (1).
    shade = obj.data.color_attributes.new(name="rib", type="FLOAT_COLOR", domain="POINT")
    along = obj.data.color_attributes.new(name="along", type="FLOAT_COLOR", domain="POINT")
    for i, (rib_item, along_item) in enumerate(zip(shade.data, along.data)):
        v = 1.0 - abs(-1.0 + 2.0 * (i % COLUMNS) / (COLUMNS - 1))
        rib_item.color = (v, v, v, 1.0)
        t = (i // COLUMNS) / rows
        along_item.color = (t, t, t, 1.0)
    solid = obj.modifiers.new("Solidify", "SOLIDIFY")
    solid.thickness = thickness
    solid.offset = 0.0
    # The far side of the sheet and its edge take the underside's material.
    solid.material_offset = 1
    solid.material_offset_rim = 1
    smooth = obj.modifiers.new("Subdivision", "SUBSURF")
    smooth.levels = smooth.render_levels = 2
    return obj


def kelp_material(name, base, mid, tip, gloss=0.4, through=0.3):
    """Wet kelp: dark where it leaves the knot, golden towards the tip,
    paler along the midrib and darker at the margin, faintly ribbed along
    its length, blotched, with light showing through."""
    mat = material(name, mid, roughness=0.42, coat_weight=gloss, coat_roughness=0.3, sheen_weight=0.3)
    tree = mat.node_tree
    shader = principled(mat)
    along = tree.nodes.new("ShaderNodeAttribute")
    along.attribute_name = "along"
    rib = tree.nodes.new("ShaderNodeAttribute")
    rib.attribute_name = "rib"
    ramp = color_ramp(tree, [(0.0, base), (0.4, mid), (1.0, tip)])
    tree.links.new(along.outputs["Fac"], ramp.inputs[0])

    coords = tree.nodes.new("ShaderNodeTexCoord")
    blotch = tree.nodes.new("ShaderNodeTexNoise")
    blotch.inputs["Scale"].default_value = 3.0
    blotch.inputs["Detail"].default_value = 4.0
    tree.links.new(coords.outputs["Object"], blotch.inputs["Vector"])
    # Lighter along the midrib, a thin dark line at the very margin.
    ridge = remap(tree, rib.outputs["Fac"], 0.0, 1.0, 0.84, 1.12)
    margin = remap(tree, rib.outputs["Fac"], 0.0, 0.10, 0.74, 1.0)
    veins = remap(tree, math_node(tree, "SINE", math_node(tree, "MULTIPLY", rib.outputs["Fac"], 24.0)), -1.0, 1.0, 0.92, 1.05)
    light = math_node(tree, "MULTIPLY", math_node(tree, "MULTIPLY", math_node(tree, "MULTIPLY", ridge, margin), veins),
                      remap(tree, blotch.outputs[0], 0.3, 0.7, 0.86, 1.12))
    tone = tree.nodes.new("ShaderNodeHueSaturation")
    tree.links.new(ramp.outputs["Color"], tone.inputs["Color"])
    tree.links.new(light, tone.inputs["Value"])
    tree.links.new(tone.outputs["Color"], shader.inputs["Base Color"])

    # Fine ribs running the length of the frond, and a leathery grain.
    stripes = math_node(tree, "SINE", math_node(tree, "MULTIPLY", rib.outputs["Fac"], 24.0))
    grain = tree.nodes.new("ShaderNodeTexNoise")
    grain.inputs["Scale"].default_value = 34.0
    grain.inputs["Detail"].default_value = 3.0
    tree.links.new(coords.outputs["Object"], grain.inputs["Vector"])
    relief = math_node(tree, "ADD", math_node(tree, "MULTIPLY", stripes, 0.35), math_node(tree, "MULTIPLY", grain.outputs[0], 0.7))
    bumps = tree.nodes.new("ShaderNodeBump")
    bumps.inputs["Strength"].default_value = 0.3
    bumps.inputs["Distance"].default_value = 0.008
    tree.links.new(relief, bumps.inputs["Height"])
    tree.links.new(bumps.outputs["Normal"], shader.inputs["Normal"])
    translucent(mat, through)
    return mat


# --- The tile -------------------------------------------------------------------

def rounded_square(half, radius, per_corner=20):
    """The outline of a square with rounded corners, anticlockwise."""
    points = []
    inner = half - radius
    for cx, cy, start in ((inner, inner, 0.0), (-inner, inner, 90.0), (-inner, -inner, 180.0), (inner, -inner, 270.0)):
        for i in range(per_corner + 1):
            a = math.radians(start + 90.0 * i / per_corner)
            points.append((cx + radius * math.cos(a), cy + radius * math.sin(a)))
    return points


def glass_tile(location, tilt, half=1.3, corner=0.36, border=0.14, roll=0.0):
    """A pane of glass behind the plant, and smaller than it, so the
    fronds reach out past its edges. Aero glass: a border of clear,
    polished glass, rounded like the rim of a lens so that it catches the
    light along two sides and goes deep along the other two, and inside
    it a frosted pane with a sunset behind it, coral in one corner and
    indigo in the other. Nothing else: no sparkles, nothing floating.
    Built upright (in XZ, facing -Y), leaned back by `tilt` to face the
    camera and turned by `roll` in its own plane.
    """
    frame = empty(location, name="Tile")
    frame.rotation_mode = "QUATERNION"
    frame.rotation_quaternion = Quaternion((1.0, 0.0, 0.0), tilt) @ Quaternion((0.0, 1.0, 0.0), roll)
    outer, inner = rounded_square(half, corner), rounded_square(half - border, corner - border)
    n = len(outer)
    sunk, behind = 0.0, 0.22

    def painted(tree):
        """The colours behind the glass, at this point of the tile."""
        x, z = coordinate(tree, "X"), coordinate(tree, "Z")
        slant = math_node(tree, "SUBTRACT", math_node(tree, "MULTIPLY", x, 0.55), math_node(tree, "MULTIPLY", z, 0.84))
        ramp = color_ramp(tree, [(0.0, "#ffa064"), (0.30, "#ff5c8d"), (0.62, "#9a3df0"), (1.0, "#3626b4")])
        tree.links.new(remap(tree, slant, -1.2 * half, 1.2 * half), ramp.inputs[0])
        colour = ramp.outputs["Color"]
        # Pools of other light in it, the way a frosted window shows the
        # lamps of the room behind: pink behind the heart, magenta to the
        # upper right, blue to the lower left.
        for cx, cz, radius, tint, amount in ((0.0, 0.12 * half, 0.80 * half, "#ff9fd2", 0.50), (0.70 * half, 0.62 * half, 0.85 * half, "#ff4fc3", 0.50),
                                             (-0.68 * half, -0.60 * half, 0.95 * half, "#5a5cff", 0.55)):
            dx, dz = math_node(tree, "SUBTRACT", x, cx), math_node(tree, "SUBTRACT", z, cz)
            away = math_node(tree, "SQRT", math_node(tree, "ADD", math_node(tree, "MULTIPLY", dx, dx), math_node(tree, "MULTIPLY", dz, dz)))
            pool = math_node(tree, "MULTIPLY", math_node(tree, "POWER", remap(tree, away, 0.0, radius, 1.0, 0.0), 1.5), amount)
            colour = mix_color(tree, pool, colour, tint)
        return x, z, colour

    # --- The border: a moulding of polished glass, standing proud of the
    # pane and rounded across its width.
    clear = material("TileRim", "#f0e6ff", roughness=0.05, coat_weight=1.0, coat_roughness=0.03)
    tree = clear.node_tree
    x, z, colour = painted(tree)
    across = tree.nodes.new("ShaderNodeAttribute")
    across.attribute_name = "across"
    glass = mix_color(tree, 0.20, colour, "#ffffff")
    # Glass is palest where it is thickest: along the crown of the moulding.
    crown = math_node(tree, "SINE", math_node(tree, "MULTIPLY", across.outputs["Fac"], math.pi))
    glass = mix_color(tree, math_node(tree, "MULTIPLY", math_node(tree, "POWER", crown, 2.0), 0.24), glass, "#ffffff")
    # Lit from the upper left, like everything else here: paler along the
    # top and the left, deeper along the bottom and the right.
    lit = remap(tree, math_node(tree, "SUBTRACT", z, x), -1.6 * half, 1.6 * half)
    glass = mix_color(tree, remap(tree, lit, 0.5, 1.0, 0.0, 0.14), glass, "#ffffff")
    glass = mix_color(tree, remap(tree, lit, 0.5, 0.0, 0.0, 0.30), glass, mix_color(tree, 0.5, colour, "#22105e"))
    # Faint streaks slanting across it, no two the same width.
    streaks = tree.nodes.new("ShaderNodeTexNoise")
    streaks.noise_dimensions = "1D"
    streaks.inputs["Scale"].default_value = 1.0
    streaks.inputs["Detail"].default_value = 1.0
    tree.links.new(math_node(tree, "MULTIPLY", math_node(tree, "ADD", x, z), 0.7071 / half * 2.6), streaks.inputs["W"])
    glass = mix_color(tree, remap(tree, streaks.outputs[0], 0.52, 0.60, 0.0, 0.22), glass, "#ffffff")
    # Its two edges are dark: the outer one where the glass ends, the inner
    # one where it meets the pane.
    deep = mix_color(tree, 0.74, colour, "#221060")
    glass = mix_color(tree, remap(tree, across.outputs["Fac"], 0.14, 0.03, 0.0, 0.80), glass, deep)
    glass = mix_color(tree, remap(tree, across.outputs["Fac"], 0.88, 0.98, 0.0, 0.55), glass, deep)
    shader = principled(clear)
    tree.links.new(glass, shader.inputs["Base Color"])
    tree.links.new(glass, shader.inputs["Emission Color"])
    shader.inputs["Emission Strength"].default_value = 0.2
    arc = 16
    profile = ([(0.0, behind)] + [(k / arc, -0.02 - 0.062 * max(0.0, math.sin(math.pi * k / arc)) ** 0.75) for k in range(arc + 1)]
               + [(1.0, sunk + 0.004)])
    verts, values = [], []
    for (ox, oz), (ix, iz) in zip(outer, inner):
        for t, y in profile:
            verts.append((ox + (ix - ox) * t, y, oz + (iz - oz) * t))
            values.append(t)
    m = len(profile)
    faces = [(i * m + k, ((i + 1) % n) * m + k, ((i + 1) % n) * m + k + 1, i * m + k + 1) for i in range(n) for k in range(m - 1)]
    rim = mesh_object("TileRim", verts, faces, clear)
    rim.parent = frame
    layer = rim.data.color_attributes.new(name="across", type="FLOAT_COLOR", domain="POINT")
    for item, value in zip(layer.data, values):
        item.color = (value, value, value, 1.0)
    tidy = bmesh.new()
    tidy.from_mesh(rim.data)
    bmesh.ops.recalc_face_normals(tidy, faces=tidy.faces)
    tidy.to_mesh(rim.data)
    tidy.free()

    # --- The pane: frosted glass with the light behind it.
    frosted = material("TilePane", "#a040e0", roughness=0.42, coat_weight=0.5, coat_roughness=0.12)
    tree = frosted.node_tree
    x, z, colour = painted(tree)
    # Frost: cloudy in patches, with a fine grain.
    coords = tree.nodes.new("ShaderNodeTexCoord")
    cloud, grain = tree.nodes.new("ShaderNodeTexNoise"), tree.nodes.new("ShaderNodeTexNoise")
    cloud.inputs["Scale"].default_value, grain.inputs["Scale"].default_value = 1.6, 300.0
    cloud.inputs["Detail"].default_value = 2.0
    for node in (cloud, grain):
        tree.links.new(coords.outputs["Object"], node.inputs["Vector"])
    tone = tree.nodes.new("ShaderNodeHueSaturation")
    tree.links.new(colour, tone.inputs["Color"])
    tree.links.new(math_node(tree, "MULTIPLY", remap(tree, cloud.outputs[0], 0.3, 0.7, 0.90, 1.10), remap(tree, grain.outputs[0], 0.3, 0.7, 0.95, 1.05)),
                   tone.inputs["Value"])
    # The gloss of glass: everything above a curve from the middle of the
    # left edge to the top right corner is a shade lighter, as if a bright
    # window were reflected there; and one thin streak below it.
    curve = math_node(tree, "ADD", math_node(tree, "ADD", 0.2 * half, math_node(tree, "MULTIPLY", x, 0.55)),
                      math_node(tree, "MULTIPLY", math_node(tree, "MULTIPLY", x, x), 0.25 / half))
    above = math_node(tree, "SUBTRACT", z, curve)
    gloss = math_node(tree, "MULTIPLY", remap(tree, above, 0.0, 0.03 * half), remap(tree, above, 0.0, 1.3 * half, 0.15, 0.04))
    slant = math_node(tree, "MULTIPLY", math_node(tree, "ADD", x, z), 0.7071)
    streak = math_node(tree, "MULTIPLY", math_node(tree, "POWER", remap(tree, math_node(tree, "ABSOLUTE", math_node(tree, "ADD", slant, 0.52 * half)), 0.0, 0.16 * half, 1.0, 0.0), 2.0), 0.07)
    shown = mix_color(tree, math_node(tree, "ADD", gloss, streak), tone.outputs["Color"], "#ffffff")
    # Deeper towards the edges, where the glass runs in under its border.
    ex, ez = math_node(tree, "ABSOLUTE", x), math_node(tree, "ABSOLUTE", z)
    edge = math_node(tree, "MAXIMUM", ex, ez)
    shown = mix_color(tree, remap(tree, edge, 0.62 * half, 0.90 * half, 0.0, 0.30), shown, mix_color(tree, 0.6, colour, "#1a0b4e"))
    shader = principled(frosted)
    tree.links.new(shown, shader.inputs["Base Color"])
    tree.links.new(shown, shader.inputs["Emission Color"])
    shader.inputs["Emission Strength"].default_value = 0.18
    tooth = tree.nodes.new("ShaderNodeBump")
    tooth.inputs["Strength"].default_value = 0.06
    tooth.inputs["Distance"].default_value = 0.004
    tree.links.new(grain.outputs[0], tooth.inputs["Height"])
    tree.links.new(tooth.outputs["Normal"], shader.inputs["Normal"])
    spread = rounded_square(half - border + 0.03, corner - border + 0.03)
    pane = mesh_object("TilePane", [(px, sunk, pz) for px, pz in spread], [tuple(range(len(spread)))], frosted, smooth=False)
    pane.parent = frame

    # --- Its shadow: painted, not cast, so that it is the same soft edge
    # all the way round and a little heavier underneath, whatever the lamps
    # are doing. (A surface for real shadows to fall on catches those of
    # the fronds too, and greys the whole picture.)
    shade = bpy.data.materials.new("TileShadow")
    tree = tree_of(shade)
    tree.nodes.clear()
    tree.nodes.new("ShaderNodeOutputMaterial")
    black = tree.nodes.new("ShaderNodeEmission")
    black.inputs["Color"].default_value = (0.0, 0.0, 0.0, 1.0)
    # How far outside the tile's rounded outline this point is.
    qx = math_node(tree, "MAXIMUM", math_node(tree, "SUBTRACT", math_node(tree, "ABSOLUTE", coordinate(tree, "X")), half - corner), 0.0)
    qz = math_node(tree, "MAXIMUM", math_node(tree, "SUBTRACT", math_node(tree, "ABSOLUTE", coordinate(tree, "Z")), half - corner), 0.0)
    outside = math_node(tree, "SUBTRACT", math_node(tree, "SQRT", math_node(tree, "ADD", math_node(tree, "MULTIPLY", qx, qx), math_node(tree, "MULTIPLY", qz, qz))), corner)
    see_through(tree, black.outputs[0], math_node(tree, "MULTIPLY", math_node(tree, "POWER", remap(tree, outside, -0.10, 0.16, 1.0, 0.0), 2.0), 0.42))
    wide = half + 0.3
    ground = mesh_object("TileShadow", [(-wide, 0.0, -wide), (wide, 0.0, -wide), (wide, 0.0, wide), (-wide, 0.0, wide)], [(0, 1, 2, 3)], shade, smooth=False)
    ground.location = (0.015, behind + 0.02, -0.055)
    ground.parent = frame
    ground.visible_shadow = False
    return frame


# --- The picture ----------------------------------------------------------------

def build(tile):
    scene = bpy.context.scene
    world(scene, srgb("#27403f"), 0.55)
    rng = random.Random(5)

    # --- The fruit ---
    jelly = material(
        "Heart", "#7ddc4a", roughness=0.06,
        subsurface_weight=1.0, subsurface_radius=(0.45, 0.85, 0.15), subsurface_scale=0.12,
        coat_weight=1.0, coat_roughness=0.02, ior=1.45,
        emission_color="#9be34a", emission_strength=0.05,
    )
    # Yellow-green where the light comes in, deeper green below.
    gradient(jelly, [(0.0, "#2f9e3a"), (0.45, "#74d84a"), (1.0, "#dff46a")], "Z", 0.15, 1.10, space="World")
    body = heart(jelly, size=1.1, front=0.37, back=0.26)
    body.location = (0.0, -0.14, 0.64)
    # Leaning back a little to look up at you, and not quite straight.
    body.rotation_euler = (math.radians(-10.0), math.radians(-3.0), math.radians(-6.0))

    # --- The plant ---
    upper = kelp_material("Kelp", "#3f420e", "#817a1a", "#c9b136")
    under = kelp_material("KelpUnder", "#35350c", "#5f5914", "#917f23", gloss=0.2, through=0.2)
    mats = (upper, under)
    #      name     azimuth length width lean  droop  curl   twist
    for label, azimuth, length, width, lean, droop, curl, twist in [
        # Either side of the heart and behind it: two tall fronds that
        # stand, lean out and roll over at the top.
        ("TallL", -118.0, 2.30, 0.37, 6.0, 100.0, 3.4, (-0.9, -0.4)),
        ("TallR", 124.0, 2.65, 0.39, 4.0, 70.0, 3.0, (0.95, 0.4)),
        ("Young", 175.0, 1.60, 0.24, 4.0, 40.0, 1.6, (0.0, 0.3)),
        # Lower down: out, over and down like the tails of a bow; one ends
        # in a scroll.
        ("ArchL", -84.0, 2.45, 0.39, 30.0, 158.0, 5.2, (-0.5, -0.9)),
        ("ArchR", 78.0, 2.40, 0.41, 34.0, 162.0, -1.4, (0.5, 0.9)),
        # Towards you: these fall forward and hold the heart from below.
        ("CollarL", -26.0, 1.30, 0.36, 58.0, 108.0, 1.6, (0.0, 0.0)),
        ("CollarR", 30.0, 1.12, 0.32, 62.0, 102.0, 1.2, (0.0, 0.0)),
    ]:
        frond(label, mats, azimuth, length, width, lean, droop, curl, twist, sway=rng.uniform(-0.04, 0.04),
              frill=0.075, frills=rng.uniform(3.0, 3.8), thickness=0.018, cup=0.22, seed=rng.uniform(0.0, TAU))

    # The knot they all grow from, and the roots under it.
    stem = material("Stem", "#6a6a1c", roughness=0.5, coat_weight=0.25)
    bump(stem, "noise", scale=24.0, strength=0.3, distance=0.012)
    knot = ball_data("Knot", 3, stem)
    instance(knot, (0.0, -0.02, 0.0), scale=(0.19, 0.19, 0.15))
    roots, thick = [], []
    for k in range(6):
        a = TAU * k / 6 + rng.uniform(-0.3, 0.3)
        spread, depth = rng.uniform(0.10, 0.40), rng.uniform(0.6, 1.1)
        p1, p2 = rng.uniform(0.0, TAU), rng.uniform(0.0, TAU)
        path = []
        for j in range(13):
            f = j / 12
            path.append(Vector((math.cos(a) * spread * f ** 0.7 + 0.07 * f * math.sin(6.0 * f + p1),
                                0.6 * math.sin(a) * spread * f ** 0.7 + 0.05 * f * math.cos(5.0 * f + p2),
                                -0.06 - depth * f)))
        strand = smooth_path(path, 4)
        roots.append(strand)
        thick.append(rng.uniform(0.75, 1.1))
        # A rootlet off the side of it.
        fork = strand[len(strand) // 2]
        away = Vector((math.cos(a + 1.3), 0.5 * math.sin(a + 1.3), -0.9)).normalized()
        roots.append(smooth_path([fork, fork + away * 0.14 + Vector((0.03, 0.0, 0.0)), fork + away * 0.3], 5))
        thick.append(0.5)
    tubes("Roots", roots, 0.036, stem, taper=lambda t: 1.0 - 0.8 * t, sides=4, scales=thick)

    # Beads of water on the heart.
    water = material("Water", "#f2fff8", roughness=0.0, transmission_weight=1.0, ior=1.33)
    bead = ball_data("Bead", 3, water)
    for x, z, r in [(-0.24, 0.18, 0.028), (0.25, 0.08, 0.020), (0.31, 0.24, 0.014), (-0.33, 0.03, 0.013)]:
        # Each sits on the surface: find the heart's front there, and which
        # way it faces.
        near = min((v for v in body.data.vertices if v.co.y < 0.0), key=lambda v: (v.co.x - x) ** 2 + (v.co.z - z) ** 2)
        drop = instance(bead, near.co + near.normal * (r * 0.2), near.normal.to_track_quat("Z", "Y"), (r, r, r * 0.55), parent=body)
        drop.visible_shadow = False

    # Bubbles on their way up (when the plant is on its own: with nothing
    # behind them but the tile's corner they are only specks).
    bubble = material("Bubble", "#eafff8", roughness=0.0, transmission_weight=1.0, ior=1.33, specular_ior_level=1.0, coat_weight=0.6)
    sockets = principled(bubble).inputs
    if "Thin Film Thickness" in sockets:
        sockets["Thin Film Thickness"].default_value = 420.0
    balls = ball_data("Bubble", 4, bubble)
    for x, y, z, r in [] if tile else [(1.30, -0.30, 1.95, 0.065), (1.44, -0.28, 2.16, 0.040), (1.20, -0.26, 2.26, 0.026),
                                       (-1.36, -0.28, 1.70, 0.045), (-1.24, -0.26, 1.90, 0.026), (-1.48, -0.3, 1.50, 0.022)]:
        instance(balls, (x, y, z), scale=r).visible_shadow = False

    # One glint, the kind a wet thing gives off in the sun.
    spark = glow("Glint", "#fffbe0", 2.5)
    points = [(0.0, 0.0, 1.0), (0.11, 0.0, 0.11), (1.0, 0.0, 0.0), (0.11, 0.0, -0.11),
              (0.0, 0.0, -1.0), (-0.11, 0.0, -0.11), (-1.0, 0.0, 0.0), (-0.11, 0.0, 0.11)]
    glint = mesh_object("Glint", points, [tuple(range(8))], spark, smooth=False)
    glint.location = (0.30, -0.62, 0.95)
    glint.scale = (0.06, 0.06, 0.06)
    glint.visible_shadow = False

    # Light: a broad key from the upper left, a rim from behind on either
    # side to pick out the edges and shine through the kelp, and a low fill
    # so the shadows keep their colour.
    area_light((-2.8, -3.6, 3.9), (0.0, 0.0, 0.6), 520.0, 3.0, "#fff4e2")
    area_light((3.3, 2.2, 2.9), (0.0, 0.0, 0.7), 620.0, 1.8, "#e6ffc4")
    area_light((-3.1, 2.5, 2.0), (0.0, 0.0, 0.7), 460.0, 1.8, "#f0ffb0")
    area_light((3.0, -3.2, 0.0), (0.0, 0.0, 0.4), 150.0, 3.4, "#d8ffe0")

    # Seen from in front and a little above, so you look into the plant.
    centre = Vector((0.0, 0.0, 0.55))
    back = Vector((0.0, -math.cos(math.radians(13.0)), math.sin(math.radians(13.0))))
    if tile:
        # Behind the plant, and centred a little under the heart, so the
        # fronds spill over it on both sides and the roots hang below it.
        up = Vector((0.0, math.sin(math.radians(13.0)), math.cos(math.radians(13.0))))
        # Turned a few degrees, too: a tile that has been knocked askew by
        # what is growing out of it.
        glass_tile(centre - back * 1.25 - up * 0.12, math.radians(-13.0), roll=math.radians(-5.0))

    # (The same framing with and without the tile: the plant is the icon,
    # and the tile is something it has outgrown.)
    camera(scene, centre + back * 10.0, centre, ortho=4.0)


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    draft = "--draft" in argv
    only = argv[argv.index("--only") + 1] if "--only" in argv else None
    out = argv[argv.index("--out") + 1] if "--out" in argv else None
    here = os.path.dirname(os.path.abspath(__file__))
    out = out or os.path.join(here, "..", "..", "assets", "icon")
    os.makedirs(out, exist_ok=True)
    for tile in (False, True):
        if only is not None and (only == "tile") != tile:
            continue
        size, samples = (512, 64) if draft else (1024, 512)
        scene = reset(samples, size, size, transparent=True)
        build(tile)
        path = os.path.join(out, "heartkelp-tile.png" if tile else "heartkelp.png")
        # No glow here: an icon wants a clean edge.
        finish(scene, path, bloom=0.0, shoulder=0.8)
        print(f"rendered {path}")


main()
