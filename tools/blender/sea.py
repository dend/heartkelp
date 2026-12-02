"""Sea life for Heartkelp's backgrounds: jellyfish, fish, kelp, and the
things that live in a tide pool. Each is built from its anatomy, so the
parts join where they join on the animal.

Everything here returns Blender mesh data or objects made with `kit`.
"""

import math
import random

import bpy
from mathutils import Euler, Quaternion, Vector, noise

from kit import (
    TAU, ball_data, caustics, color_ramp, coordinate, empty, fog, glow, instance, lathe, material, math_node, mesh_data,
    mesh_object, mix_color, principled, remap, see_through, smooth_path, srgb, sun, surface_of, translucent, tree_of, tubes,
)


def paint(mesh, name, values):
    """Store one number per vertex on `mesh` for its material to read
    through an Attribute node (as `name`)."""
    layer = mesh.color_attributes.new(name=name, type="FLOAT_COLOR", domain="POINT")
    for item, v in zip(layer.data, values):
        item.color = (v, v, v, 1.0)


def attribute(tree, name):
    node = tree.nodes.new("ShaderNodeAttribute")
    node.attribute_name = name
    return node.outputs["Fac"]


# --- The water itself -----------------------------------------------------------

def water(scene, surface, scatter, absorb, forward=0.45, bounces=2, reach=(140.0, 140.0, 45.0)):
    """Fill the scene with sea water up to the height `surface`: a real
    volume, so light fades and changes colour with every metre it
    travels, far things sink into the colour of the water, and shafts of
    sunlight show in it.

    `scatter` and `absorb` are what a metre of this water does to red,
    green and blue light: how much of it is turned aside, and how much is
    swallowed. All sea water swallows red first; kelp water is green and
    a little murky, water over a reef clear and blue. Light that is
    turned aside mostly carries on the way it was going (`forward`).
    The colour the water seems to have at a distance is scatter over
    (scatter + absorb), channel by channel.
    """
    scene.cycles.volume_bounces = bounces
    mat = bpy.data.materials.new("Water")
    tree = tree_of(mat)
    tree.nodes.clear()
    out = tree.nodes.new("ShaderNodeOutputMaterial")
    turned, swallowed = tree.nodes.new("ShaderNodeVolumeScatter"), tree.nodes.new("ShaderNodeVolumeAbsorption")
    most = max(scatter)
    turned.inputs["Color"].default_value = (*(c / most for c in scatter), 1.0)
    turned.inputs["Density"].default_value = most
    turned.inputs["Anisotropy"].default_value = forward
    most = max(absorb)
    swallowed.inputs["Color"].default_value = (*(1.0 - c / most for c in absorb), 1.0)
    swallowed.inputs["Density"].default_value = most
    both = tree.nodes.new("ShaderNodeAddShader")
    tree.links.new(turned.outputs[0], both.inputs[0])
    tree.links.new(swallowed.outputs[0], both.inputs[1])
    tree.links.new(both.outputs[0], out.inputs["Volume"])
    x, y, z = reach
    return mesh_object("Water", [(-x, -y, surface - z), (x, -y, surface - z), (x, y, surface - z), (-x, y, surface - z),
                                 (-x, -y, surface), (x, -y, surface), (x, y, surface), (-x, y, surface)],
                       [(0, 3, 2, 1), (4, 5, 6, 7), (0, 1, 5, 4), (1, 2, 6, 5), (2, 3, 7, 6), (3, 0, 4, 7)], mat, smooth=False)


def sunbeams(direction_from, strength, color, surface, cells=0.7, dim=0.12, seed=0.0, patches=0.22, shade=0.03):
    """The sun as it arrives under the sea. The swell on the surface works
    as a sheet of lenses: it gathers the light into a net of bright lines
    and leaves the meshes of the net dimmer. Under water that net is what
    dances on the sand, and the bright lines hang down through the water
    as curtains of light.

    The net is a sheet just under `surface` that only shadows see: it
    lets `dim` of the light through between its lines and all of it on
    them. Over that, in patches about `1 / patches` metres across, the
    light comes and goes (down to `shade` of it): cloud, foam, whatever
    floats up there. It is those patches that make the broad beams.
    """
    lamp = sun(direction_from, strength, color, angle=0.035)
    mat = bpy.data.materials.new("Swell")
    tree = tree_of(mat)
    tree.nodes.clear()
    out = tree.nodes.new("ShaderNodeOutputMaterial")
    clear = tree.nodes.new("ShaderNodeBsdfTransparent")
    tree.links.new(clear.outputs[0], out.inputs["Surface"])
    geometry = tree.nodes.new("ShaderNodeNewGeometry")

    def net(size, warp, shift, width):
        noise = tree.nodes.new("ShaderNodeTexNoise")
        noise.inputs["Scale"].default_value = size * 0.45
        tree.links.new(geometry.outputs["Position"], noise.inputs["Vector"])
        bend = tree.nodes.new("ShaderNodeVectorMath")
        bend.operation = "MULTIPLY_ADD"
        tree.links.new(noise.outputs["Color"], bend.inputs[0])
        bend.inputs[1].default_value = (warp, warp, 0.0)
        tree.links.new(geometry.outputs["Position"], bend.inputs[2])
        moved = tree.nodes.new("ShaderNodeVectorMath")
        moved.operation = "ADD"
        tree.links.new(bend.outputs[0], moved.inputs[0])
        moved.inputs[1].default_value = (shift * 7.3 + seed, shift * 3.1 - seed, 0.0)
        cellular = tree.nodes.new("ShaderNodeTexVoronoi")
        cellular.voronoi_dimensions = "2D"
        cellular.feature = "DISTANCE_TO_EDGE"
        cellular.inputs["Scale"].default_value = size
        tree.links.new(moved.outputs[0], cellular.inputs["Vector"])
        return math_node(tree, "POWER", remap(tree, cellular.outputs["Distance"], 0.0, width, 1.0, 0.0), 2.0)

    lines = math_node(tree, "MINIMUM", math_node(tree, "ADD", net(cells, 1.3, 0.0, 0.16), math_node(tree, "MULTIPLY", net(cells * 1.9, 0.7, 1.0, 0.14), 0.6)), 1.0)
    patch = tree.nodes.new("ShaderNodeTexNoise")
    patch.inputs["Scale"].default_value = patches
    patch.inputs["Detail"].default_value = 2.0
    tree.links.new(geometry.outputs["Position"], patch.inputs["Vector"])
    amount = math_node(tree, "MULTIPLY", math_node(tree, "ADD", dim, math_node(tree, "MULTIPLY", lines, 1.0 - dim)), remap(tree, patch.outputs[0], 0.44, 0.60, shade, 1.0))
    grey = tree.nodes.new("ShaderNodeCombineColor")
    for socket in grey.inputs[:3]:
        tree.links.new(amount, socket)
    tree.links.new(grey.outputs[0], clear.inputs["Color"])
    sheet = mesh_object("Swell", [(-150.0, -150.0, 0.0), (150.0, -150.0, 0.0), (150.0, 150.0, 0.0), (-150.0, 150.0, 0.0)], [(0, 1, 2, 3)], mat, smooth=False)
    sheet.location = (0.0, 0.0, surface - 0.05)
    sheet.visible_camera = sheet.visible_diffuse = sheet.visible_glossy = sheet.visible_transmission = sheet.visible_volume_scatter = False
    return lamp


# --- Jellyfish ------------------------------------------------------------------

def ghost(name, color, pale, strength=1.6, thin=0.08, thick=0.8, blend=0.4, canals=0, fade=None, mottle=0.0, spots=0.0):
    """The stuff a jellyfish is made of: light that is faint where you look
    straight through it and strong along its edges, where you look through
    more of it. `canals` draws that many fine lines out from the middle,
    the way a bell is veined; `fade` (z0, z1) lets it die away towards z0."""
    m = glow(name, color, strength)
    tree = m.node_tree
    emission = next(n for n in tree.nodes if n.type == "EMISSION")
    weight = tree.nodes.new("ShaderNodeLayerWeight")
    weight.inputs["Blend"].default_value = blend
    amount = math_node(tree, "POWER", weight.outputs["Facing"], 1.4)
    if canals:
        x, y = coordinate(tree, "X"), coordinate(tree, "Y")
        angle = math_node(tree, "ARCTAN2", y, x)
        wave = math_node(tree, "ABSOLUTE", math_node(tree, "SINE", math_node(tree, "MULTIPLY", angle, canals / 2.0)))
        line = math_node(tree, "POWER", wave, 30.0)
        # Nothing at the crown, where they would all run together.
        radius = math_node(tree, "SQRT", math_node(tree, "ADD", math_node(tree, "MULTIPLY", x, x), math_node(tree, "MULTIPLY", y, y)))
        line = math_node(tree, "MULTIPLY", line, remap(tree, radius, 0.12, 0.55, 0.0, 0.5))
        amount = math_node(tree, "MAXIMUM", amount, line)
    if spots > 0.0:
        # Pale freckles over the top of the bell, as the spotted jellies have.
        coords = tree.nodes.new("ShaderNodeTexCoord")
        cells = tree.nodes.new("ShaderNodeTexVoronoi")
        cells.inputs["Scale"].default_value = spots
        tree.links.new(coords.outputs["Object"], cells.inputs["Vector"])
        dot = remap(tree, cells.outputs["Distance"], 0.16, 0.24, 0.5, 0.0)
        dot = math_node(tree, "MULTIPLY", dot, remap(tree, coordinate(tree, "Z"), 0.05, 0.3, 0.0, 1.0))
        amount = math_node(tree, "MAXIMUM", amount, dot)
    ramp = color_ramp(tree, [(0.0, pale), (0.55, color), (1.0, color)], "LINEAR")
    tree.links.new(amount, ramp.inputs[0])
    tree.links.new(ramp.outputs["Color"], emission.inputs["Color"])
    light = remap(tree, amount, 0.0, 1.0, strength * 0.22, strength * 1.5)
    alpha = remap(tree, amount, 0.0, 1.0, thin, thick)
    if fade is not None:
        along = remap(tree, coordinate(tree, "Z"), fade[0], fade[1], 0.12, 1.0)
        light = math_node(tree, "MULTIPLY", light, along)
        alpha = math_node(tree, "MULTIPLY", alpha, along)
    if mottle > 0.0:
        # Jelly is cloudy, not glass: denser here, thinner there.
        coords = tree.nodes.new("ShaderNodeTexCoord")
        cloud = tree.nodes.new("ShaderNodeTexNoise")
        cloud.inputs["Scale"].default_value = 3.5
        cloud.inputs["Detail"].default_value = 3.0
        tree.links.new(coords.outputs["Object"], cloud.inputs["Vector"])
        dense = remap(tree, cloud.outputs[0], 0.3, 0.7, 1.0 - mottle, 1.0 + mottle)
        light = math_node(tree, "MULTIPLY", light, dense)
        alpha = math_node(tree, "MULTIPLY", alpha, dense)
    tree.links.new(light, emission.inputs["Strength"])
    see_through(tree, emission.outputs[0], alpha)
    return m


def frilled_ribbon(name, centers, sides, widths, frill, cycles, mats=(), columns=7, seed=0.0):
    """Mesh data for a strip along `centers`, `widths[i]` to either side
    along `sides[i]`, whose two edges are gathered into ruffles: `frill`
    high, `cycles` of them along the length, the two edges out of step."""
    verts, faces = [], []
    n = len(centers)
    for i in range(n):
        c, side = Vector(centers[i]), Vector(sides[i]).normalized()
        tangent = (Vector(centers[min(i + 1, n - 1)]) - Vector(centers[max(i - 1, 0)])).normalized()
        normal = side.cross(tangent).normalized()
        t = i / (n - 1)
        for k in range(columns):
            v = -1.0 + 2.0 * k / (columns - 1)
            pace, shift = (1.0, 0.0) if v < 0.0 else (1.17, 1.9)
            # Two sizes of gather, so no stretch of edge repeats the last.
            ruffle = frill * abs(v) ** 1.5 * (math.sin(TAU * cycles * t * pace + seed + shift)
                                              + 0.45 * math.sin(TAU * cycles * 2.37 * t * pace + 2.0 * seed + shift))
            # Gathered edges are longer than the middle: they wander
            # sideways as well.
            wander = 0.12 * frill * abs(v) * math.sin(TAU * cycles * 0.61 * t + seed * 1.3 + shift)
            verts.append(c + side * (widths[i] * v + wander) + normal * (ruffle * widths[i] / max(widths)))
    for i in range(n - 1):
        for k in range(columns - 1):
            a, b = i * columns + k, (i + 1) * columns + k
            faces.append((a, a + 1, b + 1, b))
    return mesh_data(name, verts, faces, mats)


def jellyfish(location, size, color, pale, tilt=0.0, turn=0.0, pitch=0.0, openness=0.6, seed=0, tentacles=24, reach=4.2,
              arms=1.0, spots=0.0):
    """A jellyfish, bell up, leaning `tilt` radians sideways and `pitch`
    towards the camera: the bell with its scalloped rim and its inner wall,
    the four frilled arms that hang from the middle of it, and the
    tentacles that hang from the rim. Returns the parent of all its parts.

    Whatever hangs trails behind the way it would in the water: straight
    down from a level bell, and bending back towards straight down from a
    tilted one.
    """
    rng = random.Random(seed)
    rotation = Euler((pitch, tilt, turn))
    group = empty(location, rotation, size, name="Jellyfish")
    # Straight down, as the animal sees it.
    down = rotation.to_matrix().inverted() @ Vector((0.0, 0.0, -1.0))
    drift = Vector((down.x, down.y, 0.0))

    # --- Bell: a dome that flares a little at the rim. The outside runs
    # from the crown down to the rim and round its lip; the inner wall is a
    # second, fainter surface close under it, thickest at the crown.
    radius, height = 0.80 + 0.24 * openness, 1.0 - 0.36 * openness
    steps = 30
    outside, inside = [], []
    for i in range(steps):
        a = i / (steps - 1)
        angle = a * math.pi / 2.0 * 1.10
        flare = 1.0 + 0.07 * a ** 6
        outside.append((radius * flare * math.sin(angle) ** 0.86, height * math.cos(angle)))
        inside.append((radius * (0.84 + 0.13 * a) * flare * math.sin(angle) ** 0.86, height * (0.80 * math.cos(angle) - 0.02)))
    rim_r, rim_z = outside[-1]
    lobes = 16

    def scallop(u, phi):
        return 1.0 + 0.06 * u ** 8 * math.cos(lobes * phi)

    outer = lathe("Bell", outside + [(rim_r * 0.99, rim_z - 0.025), (rim_r * 0.955, rim_z - 0.012)], 96, scallop,
                  (ghost("Bell", color, pale, 1.9, 0.11, 0.82, canals=0 if spots else lobes, mottle=0.25, spots=spots),))
    instance(outer, parent=group)
    inner = lathe("BellInside", inside[::-1], 96, lambda u, phi: 1.0 + 0.06 * (1.0 - u) ** 8 * math.cos(lobes * phi),
                  (ghost("BellInside", color, pale, 0.9, 0.04, 0.34, blend=0.3),))
    instance(inner, parent=group)

    # --- Arms: four frilled ribbons from the mouth, under the middle of
    # the bell. They start together and part as they fall, each turning
    # about its own length.
    under = inside[0][1]
    lace = ghost("Arms", color, pale, 1.35, 0.14, 0.62, blend=0.7, fade=(-reach * 0.95 * arms, 0.0), mottle=0.2)
    for k in range(4):
        start = TAU * (k + 0.5) / 4 + rng.uniform(-0.25, 0.25)
        length = reach * arms * rng.uniform(0.68, 0.90)
        twist, p1, p2 = rng.uniform(1.6, 2.6) * rng.choice((-1.0, 1.0)), rng.uniform(0.0, TAU), rng.uniform(0.0, TAU)
        centers, sides, widths = [], [], []
        count = 220
        for j in range(count):
            s = j / (count - 1)
            out = 0.05 + 0.24 * s ** 1.1 + 0.05 * s * math.sin(3.0 * s + p1)
            around = start + 0.45 * s * math.sin(2.0 * s + p2)
            p = Vector((out * math.cos(around), out * math.sin(around), under - s * length)) + drift * (0.42 * length * s * s)
            centers.append(p)
            sides.append((math.cos(start + twist * s), math.sin(start + twist * s), 0.0))
            # Broad under the bell, a long taper to nothing.
            widths.append(0.25 * (0.3 + 0.7 * math.sin(math.pi * min(1.0, s * 1.5 + 0.14)) ** 0.7) * (1.0 - s) ** 0.6 + 0.004)
        ribbon = frilled_ribbon("Arm", centers, sides, widths, 0.055, length * 6.0, (lace,), columns=9, seed=rng.uniform(0.0, TAU))
        instance(ribbon, parent=group)
    # The mouth itself: a short stalk joining the arms to the bell.
    throat = lathe("Mouth", [(0.0, under + 0.02), (0.15, under), (0.11, under - 0.10), (0.07, under - 0.24), (0.0, under - 0.27)], 24, None, (lace,))
    instance(throat, parent=group)

    # --- A bead of light in every notch of the rim.
    bead = ball_data("RimLight", 2, glow("RimLight", pale, 5.0))
    for k in range(lobes):
        phi = TAU * (k + 0.5) / lobes
        instance(bead, (rim_r * 0.95 * math.cos(phi), rim_r * 0.95 * math.sin(phi), rim_z - 0.015), scale=0.02, parent=group)

    # --- Tentacles: fine threads from the rim, one between each pair of
    # scallops, moving together like a curtain.
    wave, phase = rng.uniform(0.9, 1.4), rng.uniform(0.0, TAU)
    paths = []
    for k in range(tentacles):
        phi = TAU * (k + 0.5) / tentacles + rng.uniform(-0.04, 0.04)
        length = reach * rng.uniform(0.45, 1.0)
        own, curl = rng.uniform(0.0, TAU), rng.uniform(0.5, 1.5)
        path = []
        count = max(14, int(length / 0.08))
        for j in range(count + 1):
            s = j / count
            d = s * length
            # A little inwards at first (they hang from under the rim),
            # then wherever the water takes them.
            r = rim_r * (0.97 - 0.06 * math.sin(math.pi * min(1.0, s * 2.0)))
            sway = 0.07 * d * math.sin(wave * d + phase + 0.9 * math.cos(phi)) + 0.03 * d * math.sin(2.1 * d + own)
            # The last of it curls.
            sway += 0.05 * curl * max(0.0, s - 0.7) ** 2 * length * math.sin(9.0 * s + own)
            p = Vector((r * math.cos(phi) - sway * math.sin(phi), r * math.sin(phi) + sway * math.cos(phi), rim_z - 0.02 - d))
            path.append(p + drift * (0.42 * length * s * s))
        paths.append(path)
    thread = ghost("Tentacles", color, pale, 1.5, 0.5, 0.9, fade=(-reach, rim_z))
    strands = tubes("Tentacles", paths, 0.011, thread, taper=lambda t: 1.0 - 0.8 * t, sides=2)
    strands.parent = group
    return group


# --- Fish -----------------------------------------------------------------------

# The body from nose to tail root: how far along (0..1), then how high the
# back stands above the middle line, how deep the belly hangs below it, and
# half the width.
FISH_BODY = [
    (0.000, 0.000, 0.000, 0.000), (0.008, 0.030, 0.026, 0.020), (0.030, 0.056, 0.047, 0.036), (0.09, 0.098, 0.083, 0.058),
    (0.19, 0.136, 0.122, 0.076), (0.31, 0.158, 0.146, 0.085), (0.44, 0.162, 0.150, 0.084), (0.57, 0.150, 0.134, 0.072),
    (0.70, 0.122, 0.104, 0.054), (0.82, 0.084, 0.070, 0.035), (0.92, 0.052, 0.045, 0.020), (1.00, 0.040, 0.038, 0.012),
]


def fish_mesh(name, mats, bend=0.0, depth=1.0, fork=1.0):
    """Mesh data for a fish one unit long, swimming towards +X, back to +Z.

    A lofted body (fuller below the middle line than above it), a forked
    tail, dorsal, anal, pectoral and pelvic fins as thin fans of rays, and
    eyes with pupils. `bend` swings the tail to one side, as in a stroke;
    `depth` makes the body deeper or slimmer; `fork` deepens the tail's
    notch. Material slots: body, fins, iris, pupil. The body carries
    `along` (nose to tail) and `around` (back to belly) for its material,
    the fins `ray` (across the fan) and `tip` (root to edge).
    """
    upper = smooth_path([Vector((u, top * depth, bottom * depth)) for u, top, bottom, _ in FISH_BODY], 3)
    girth = smooth_path([Vector((u, half, 0.0)) for u, _, _, half in FISH_BODY], 3)
    body_length, nose = 0.80, 0.5
    segments = 20
    verts, faces, slots = [], [], []
    along, around, ray, tip = [], [], [], []

    def vert(p, a=0.0, b=0.0, r=0.0, t=0.0):
        verts.append(Vector(p))
        along.append(a), around.append(b), ray.append(r), tip.append(t)
        return len(verts) - 1

    def profile(u):
        """(top, bottom, half width) at u, read off the smoothed stations."""
        u = min(max(u, 0.0), 1.0)
        i = 0
        while i < len(upper) - 2 and upper[i + 1].x < u:
            i += 1
        span = upper[i + 1].x - upper[i].x
        k = 0.0 if span <= 1e-9 else min(max((u - upper[i].x) / span, 0.0), 1.0)
        a, g = upper[i].lerp(upper[i + 1], k), girth[i].lerp(girth[i + 1], k)
        return a.y, a.z, g.y

    # --- Body
    rings = []
    for i, station in enumerate(upper):
        u, top, bottom = station.x, station.y, station.z
        half = girth[i].y
        x = nose - u * body_length
        if i == 0:
            rings.append([vert((x, 0.0, 0.0), u, 0.5)])
            continue
        ring = []
        for k in range(segments):
            phi = TAU * k / segments
            c, s_ = math.cos(phi), math.sin(phi)
            ring.append(vert((x, half * c, (top if s_ >= 0.0 else bottom) * s_), u, 0.5 - 0.5 * s_))
        rings.append(ring)
    for a, b in zip(rings, rings[1:]):
        for k in range(segments):
            t = (k + 1) % segments
            faces.append((a[0], b[k], b[t]) if len(a) == 1 else (a[k], b[k], b[t], a[t]))
            slots.append(0)
    end = vert((nose - body_length - 0.01, 0.0, 0.0), 1.0, 0.5)
    for k in range(segments):
        faces.append((rings[-1][k], end, rings[-1][(k + 1) % segments]))
        slots.append(0)

    def fan(points):
        """A fin from a grid of points: points[r][s] is ray r at span s."""
        rays, spans = len(points), len(points[0])
        index = [[vert(points[r][s], 0.0, 0.0, r / (rays - 1), s / (spans - 1)) for s in range(spans)] for r in range(rays)]
        for r in range(rays - 1):
            for s in range(spans - 1):
                faces.append((index[r][s], index[r][s + 1], index[r + 1][s + 1], index[r + 1][s]))
                slots.append(1)

    # --- Tail: two lobes, the rays between them shorter.
    root = nose - body_length + 0.03
    tail = []
    for r in range(15):
        a = -1.0 + 2.0 * r / 14
        spread = a * 0.68
        length = 0.235 * (1.0 - 0.52 * fork * (1.0 - abs(a) ** 1.4)) * (1.0 - 0.10 * abs(a) ** 6)
        tail.append([Vector((root - length * s * math.cos(spread), 0.0, a * 0.036 + length * s * math.sin(spread) * 1.05))
                     for s in (0.0, 0.2, 0.4, 0.6, 0.8, 1.0)])
    fan(tail)

    def ridge_fin(start, stop, height, lean, above):
        """A fin standing along the back (or hanging under the belly)."""
        grid = []
        for r in range(12):
            q = r / 11
            u = start + (stop - start) * q
            top, bottom, _ = profile(u)
            base = Vector((nose - u * body_length, 0.0, (top - 0.012) if above else -(bottom - 0.012)))
            reach = height * math.sin(math.pi * min(1.0, q * 1.08 + 0.04) ** 0.55) ** 0.75 * (1.0 - 0.35 * q)
            direction = Vector((-math.sin(lean), 0.0, math.cos(lean) if above else -math.cos(lean)))
            grid.append([base + direction * (reach * s) for s in (0.0, 0.25, 0.5, 0.75, 1.0)])
        fan(grid)

    ridge_fin(0.27, 0.72, 0.125, 0.60, True)
    ridge_fin(0.60, 0.84, 0.075, 0.70, False)

    def paddle(u, height, direction, length, spread, side):
        """A side fin: a small fan from a point on the flank."""
        _, _, half = profile(u)
        base = Vector((nose - u * body_length, side * half * 0.92, height))
        forward = Vector(direction).normalized()
        across = forward.cross(Vector((0.0, side, 0.0))).normalized()
        grid = []
        for r in range(7):
            a = -1.0 + 2.0 * r / 6
            d = (forward * math.cos(a * spread) + across * math.sin(a * spread)).normalized()
            reach = length * (1.0 - 0.28 * a * a)
            grid.append([base + across * (a * 0.012) + d * (reach * s) for s in (0.0, 0.34, 0.67, 1.0)])
        fan(grid)

    for side in (1.0, -1.0):
        paddle(0.265, -0.045 * depth, (-0.86, side * 0.42, -0.28), 0.18, 0.34, side)
        paddle(0.40, -0.118 * depth, (-0.70, side * 0.22, -0.68), 0.085, 0.30, side)

    # --- Eyes: a low dome on each side of the head, pupil in the middle.
    for side in (1.0, -1.0):
        _, _, half = profile(0.135)
        centre = Vector((nose - 0.135 * body_length, side * half * 0.93, 0.034 * depth))
        radius, lats, lons, bulge = 0.046, 6, 14, 0.38
        pole = vert(centre + Vector((0.0, side * radius * bulge, 0.0)))
        ring_sets = []
        for i in range(1, lats + 1):
            a = (math.pi / 2.0) * i / lats
            ring_sets.append([vert(centre + Vector((radius * math.sin(a) * math.cos(TAU * j / lons), side * radius * bulge * math.cos(a),
                                                    radius * math.sin(a) * math.sin(TAU * j / lons)))) for j in range(lons)])
        for j in range(lons):
            faces.append((pole, ring_sets[0][j], ring_sets[0][(j + 1) % lons]))
            slots.append(3)
        for i in range(lats - 1):
            for j in range(lons):
                t = (j + 1) % lons
                faces.append((ring_sets[i][j], ring_sets[i + 1][j], ring_sets[i + 1][t], ring_sets[i][t]))
                slots.append(3 if i < 2 else 2)

    # --- The stroke: the further back, the further to one side.
    if bend:
        for v in verts:
            back = max(0.0, nose - 0.18 - v.x)
            v.y += bend * 0.26 * back * back

    mesh = mesh_data(name, verts, faces, mats)
    for polygon, slot in zip(mesh.polygons, slots):
        polygon.material_index = slot
    for label, values in (("along", along), ("around", around), ("ray", ray), ("tip", tip)):
        paint(mesh, label, values)
    return mesh


def fish_livery(name, back, flank, belly, stripe, fin, iris="#f3efcf", shimmer="#ffb6e6", water=None, haze=(16.0, 46.0, 0.85), dapple=0.22):
    """The four materials of a fish: a body that is dark along the back and
    pale under the belly, with a stripe along the flank, scales, and a
    pearly sheen where it turns away from you; fins you can see light
    through, ribbed with rays; an iris and a pupil. With `water`, all of
    it fades into that colour with distance."""
    body = material(name + "Body", flank, roughness=0.38, coat_weight=0.18, coat_roughness=0.3)
    tree = body.node_tree
    shader = principled(body)
    around, along = attribute(tree, "around"), attribute(tree, "along")
    ramp = color_ramp(tree, [(0.0, back), (0.26, back), (0.50, flank), (0.80, belly), (1.0, belly)])
    tree.links.new(around, ramp.inputs[0])
    band = remap(tree, math_node(tree, "ABSOLUTE", math_node(tree, "SUBTRACT", around, 0.40)), 0.030, 0.055, 1.0, 0.0)
    band = math_node(tree, "MULTIPLY", band, remap(tree, along, 0.17, 0.26, 0.0, 1.0))
    painted = mix_color(tree, band, ramp.outputs["Color"], stripe)
    weight = tree.nodes.new("ShaderNodeLayerWeight")
    weight.inputs["Blend"].default_value = 0.45
    sheen = math_node(tree, "MULTIPLY", math_node(tree, "POWER", weight.outputs["Facing"], 2.0), 0.35)
    pearly = mix_color(tree, sheen, painted, shimmer)
    # The line of the gill cover, and of the mouth.
    arc = math_node(tree, "SUBTRACT", 0.235, math_node(tree, "MULTIPLY", math_node(tree, "SINE", math_node(tree, "MULTIPLY", around, math.pi)), 0.05))
    gill = remap(tree, math_node(tree, "ABSOLUTE", math_node(tree, "SUBTRACT", along, arc)), 0.0, 0.009, 0.38, 0.0)
    gill = math_node(tree, "MULTIPLY", gill, math_node(tree, "MULTIPLY", remap(tree, around, 0.14, 0.30, 0.0, 1.0), remap(tree, around, 0.72, 0.88, 1.0, 0.0)))
    mouth = math_node(tree, "MULTIPLY", remap(tree, math_node(tree, "ABSOLUTE", math_node(tree, "SUBTRACT", around, 0.57)), 0.0, 0.03, 0.7, 0.0),
                      remap(tree, along, 0.012, 0.06, 1.0, 0.0))
    drawn = mix_color(tree, math_node(tree, "MAXIMUM", gill, mouth), pearly, back)
    # No two quite the same.
    being = tree.nodes.new("ShaderNodeObjectInfo")
    varied = tree.nodes.new("ShaderNodeHueSaturation")
    tree.links.new(drawn, varied.inputs["Color"])
    tree.links.new(remap(tree, being.outputs["Random"], 0.0, 1.0, 0.485, 0.515), varied.inputs["Hue"])
    tree.links.new(remap(tree, being.outputs["Random"], 0.0, 1.0, 0.86, 1.12), varied.inputs["Value"])
    tree.links.new(varied.outputs["Color"], shader.inputs["Base Color"])
    # Scales: small cells in rows along the body.
    place = tree.nodes.new("ShaderNodeCombineXYZ")
    tree.links.new(math_node(tree, "MULTIPLY", along, 46.0), place.inputs[0])
    tree.links.new(math_node(tree, "MULTIPLY", around, 30.0), place.inputs[1])
    cells = tree.nodes.new("ShaderNodeTexVoronoi")
    cells.inputs["Scale"].default_value = 1.0
    tree.links.new(place.outputs[0], cells.inputs["Vector"])
    relief = tree.nodes.new("ShaderNodeBump")
    relief.inputs["Strength"].default_value = 0.22
    relief.inputs["Distance"].default_value = 0.004
    tree.links.new(cells.outputs["Distance"], relief.inputs["Height"])
    tree.links.new(relief.outputs["Normal"], shader.inputs["Normal"])

    fins = material(name + "Fin", fin, roughness=0.42)
    tree = fins.node_tree
    rays, edge = attribute(tree, "ray"), attribute(tree, "tip")
    ribs = math_node(tree, "ABSOLUTE", math_node(tree, "SINE", math_node(tree, "MULTIPLY", rays, 44.0)))
    tree.links.new(mix_color(tree, remap(tree, ribs, 0.0, 0.45, 0.45, 0.0), fin, back), principled(fins).inputs["Base Color"])
    translucent(fins, 0.5)
    out, surface = surface_of(fins)
    clear = tree.nodes.new("ShaderNodeBsdfTransparent")
    thin = tree.nodes.new("ShaderNodeMixShader")
    tree.links.new(remap(tree, edge, 0.2, 1.0, 0.0, 0.42), thin.inputs[0])
    tree.links.new(surface, thin.inputs[1])
    tree.links.new(clear.outputs[0], thin.inputs[2])
    tree.links.new(thin.outputs[0], out.inputs["Surface"])

    ring = material(name + "Iris", iris, roughness=0.25, metallic=0.5)
    pupil = material(name + "Pupil", "#04070b", roughness=0.04, coat_weight=1.0)
    for mat in (body, fins, ring, pupil):
        if dapple > 0.0 and mat in (body, fins):
            caustics(mat, "#e9fbff", dapple, 0.9, 1.2)
        if water is not None:
            fog(mat, water, *haze)
    return body, fins, ring, pupil


def fish_school(name, livery, bends=(-1.0, -0.5, 0.0, 0.5, 1.0), depth=1.0, fork=1.0):
    """The same fish caught at different moments of its stroke."""
    return [fish_mesh(f"{name}{i}", livery, bend, depth, fork) for i, bend in enumerate(bends)]


# --- Kelp -----------------------------------------------------------------------

def kelp_blade(name, mats=(), droop=0.35, ruffle=0.06, width=0.10, rows=72, columns=9, seed=0.0, wave=0.04):
    """Mesh data for one blade of giant kelp: one unit long along +X, broad
    along Y, hanging towards -Z as it goes.

    Long and lance-shaped, narrow where it leaves its float; a gutter
    across with a soft midrib; margins gathered into ruffles. Carries
    `along` (root to tip) and `rib` (margin to midrib) for its material.
    """
    verts, faces, along, rib = [], [], [], []
    for i in range(rows + 1):
        t = i / rows
        x = t - 0.03 * droop * t * t
        z = -droop * t ** 1.8 + wave * math.sin(TAU * 0.9 * t + seed) * t
        slope = -1.8 * droop * t ** 0.8 + wave * TAU * 0.9 * math.cos(TAU * 0.9 * t + seed) * t
        tangent = Vector((1.0, 0.0, slope)).normalized()
        normal = Vector((-tangent.z, 0.0, tangent.x))
        w = width * (0.10 + 0.90 * math.sin(math.pi * min(1.0, t * 1.01) ** 0.52) ** 0.9)
        gather = ruffle * min(1.0, t * 5.0) * (0.35 + 0.65 * w / width)
        for c in range(columns):
            v = -1.0 + 2.0 * c / (columns - 1)
            edge = abs(v)
            pace, shift = (1.0, 0.0) if v < 0.0 else (1.21, 2.3)
            lift = gather * edge ** 2.0 * (math.sin(TAU * 2.3 * t * pace + seed + shift) + 0.4 * math.sin(TAU * 6.1 * t * pace + 2.0 * seed + shift))
            gutter = 0.22 * w * (v * v - 0.35)
            reach = w * (1.0 + edge * (0.05 * math.sin(TAU * 2.3 * t * pace + seed + shift + 1.2)
                                       + 0.03 * math.sin(TAU * 7.3 * t * pace + seed * 3.0 + shift)))
            verts.append(Vector((x, reach * v, z)) + normal * (lift + gutter))
            along.append(t)
            rib.append(1.0 - edge)
    for i in range(rows):
        for c in range(columns - 1):
            a, b = i * columns + c, (i + 1) * columns + c
            faces.append((a, b, b + 1, a + 1))
    mesh = mesh_data(name, verts, faces, mats)
    paint(mesh, "along", along)
    paint(mesh, "rib", rib)
    return mesh


def kelp_material(name, base, mid, tip, through=0.5, lit="#e6f58a", gloss=0.25, water=None, haze=(14.0, 52.0, 0.5), shine=0.5):
    """A kelp blade's material: darker at the root, golden at the tip, a
    paler midrib and a darker margin, blotched and wrinkled, with light
    coming through it from behind. With `water`, it fades into that colour
    with distance."""
    mat = material(name, mid, roughness=0.46, coat_weight=gloss, coat_roughness=0.3, specular_ior_level=shine)
    tree = mat.node_tree
    shader = principled(mat)
    along, rib = attribute(tree, "along"), attribute(tree, "rib")
    ramp = color_ramp(tree, [(0.0, base), (0.45, mid), (1.0, tip)])
    tree.links.new(along, ramp.inputs[0])
    coords = tree.nodes.new("ShaderNodeTexCoord")
    blotch = tree.nodes.new("ShaderNodeTexNoise")
    blotch.inputs["Scale"].default_value = 7.0
    blotch.inputs["Detail"].default_value = 3.0
    tree.links.new(coords.outputs["Object"], blotch.inputs["Vector"])
    being = tree.nodes.new("ShaderNodeObjectInfo")
    # A pale midrib, a dark margin, wrinkles running across the blade (giant
    # kelp is puckered like seersucker), the odd freckle, and no two blades
    # the same shade.
    ridge = remap(tree, rib, 0.80, 0.97, 1.0, 1.42)
    margin = remap(tree, rib, 0.0, 0.16, 0.60, 1.0)
    wobble = math_node(tree, "MULTIPLY", blotch.outputs[0], 18.0)
    across = math_node(tree, "SINE", math_node(tree, "ADD", math_node(tree, "MULTIPLY", along, 105.0), wobble))
    puckered = math_node(tree, "MULTIPLY", remap(tree, across, -1.0, 1.0, 0.76, 1.08), remap(tree, rib, 0.75, 0.95, 1.0, 0.0))
    puckered = math_node(tree, "ADD", puckered, remap(tree, rib, 0.75, 0.95, 0.0, 1.0))
    spots = tree.nodes.new("ShaderNodeTexVoronoi")
    spots.inputs["Scale"].default_value = 26.0
    tree.links.new(coords.outputs["Object"], spots.inputs["Vector"])
    freckled = remap(tree, spots.outputs["Distance"], 0.05, 0.16, 0.74, 1.0)
    light = math_node(tree, "MULTIPLY", math_node(tree, "MULTIPLY", math_node(tree, "MULTIPLY", ridge, margin), math_node(tree, "MULTIPLY", puckered, freckled)),
                      math_node(tree, "MULTIPLY", remap(tree, blotch.outputs[0], 0.3, 0.7, 0.74, 1.2),
                                remap(tree, being.outputs["Random"], 0.0, 1.0, 0.84, 1.12)))
    tone = tree.nodes.new("ShaderNodeHueSaturation")
    tree.links.new(ramp.outputs["Color"], tone.inputs["Color"])
    tree.links.new(light, tone.inputs["Value"])
    tree.links.new(tone.outputs["Color"], shader.inputs["Base Color"])
    # The same wrinkles in relief, and fine ribs along the blade.
    lengthwise = math_node(tree, "SINE", math_node(tree, "MULTIPLY", rib, 16.0))
    relief = math_node(tree, "ADD", math_node(tree, "MULTIPLY", across, 0.7), math_node(tree, "MULTIPLY", lengthwise, 0.3))
    bumps = tree.nodes.new("ShaderNodeBump")
    bumps.inputs["Strength"].default_value = 1.0
    bumps.inputs["Distance"].default_value = 0.016
    tree.links.new(relief, bumps.inputs["Height"])
    tree.links.new(bumps.outputs["Normal"], shader.inputs["Normal"])
    # What comes through from behind carries the same markings.
    out, surface = surface_of(mat)
    through_light = tree.nodes.new("ShaderNodeBsdfTranslucent")
    glowing = tree.nodes.new("ShaderNodeHueSaturation")
    glowing.inputs["Color"].default_value = (*srgb(lit), 1.0)
    tree.links.new(math_node(tree, "MULTIPLY", math_node(tree, "MULTIPLY", ridge, margin), math_node(tree, "MULTIPLY", puckered, freckled)), glowing.inputs["Value"])
    tree.links.new(glowing.outputs["Color"], through_light.inputs["Color"])
    both = tree.nodes.new("ShaderNodeMixShader")
    both.inputs[0].default_value = through
    tree.links.new(surface, both.inputs[1])
    tree.links.new(through_light.outputs[0], both.inputs[2])
    tree.links.new(both.outputs[0], out.inputs["Surface"])
    if water is not None:
        fog(mat, water, *haze)
    return mat


def kelp_float(name, mat):
    """Mesh data for a pneumatocyst, the gas-filled bulb at the root of
    each blade: a teardrop along +X, one unit long."""
    profile = [(0.0, 0.0), (0.05, 0.02), (0.11, 0.10), (0.20, 0.28), (0.25, 0.50), (0.22, 0.72), (0.13, 0.90), (0.05, 0.98), (0.0, 1.0)]
    mesh = lathe(name, profile, 14, None, (mat,))
    # The lathe stands along Z; lay it along X.
    for v in mesh.vertices:
        v.co = (v.co.z, v.co.y, -v.co.x)
    return mesh


# --- The tide pool --------------------------------------------------------------

def starfish(name, mats=(), arms=5, seed=0, rings=40, around=260):
    """Mesh data for a sea star lying on the bottom, arms about one unit
    long.

    Built the way the animal is: a small domed disc, and arms that taper
    evenly from it to blunt, slightly lifted tips, each one round across
    and highest along its middle, none of them quite straight. The body
    is the union of those shapes, so the arms run into the disc and into
    each other the way they do on a real one. Carries `ridge` (1 along the
    middle of an arm, 0 at its edge), `out` (0 at the centre, 1 at an arm
    tip) and `disc` (1 at the very middle, 0 where the disc ends).
    """
    import numpy as np
    rng = random.Random(seed)
    steps = 28
    spines = []
    for k in range(arms):
        heading = TAU * k / arms + rng.uniform(-0.06, 0.06)
        bend = rng.uniform(-0.5, 0.5)
        length = rng.uniform(0.92, 1.06)
        pts = [(0.0, 0.0)]
        for i in range(1, steps + 1):
            a = heading + bend * ((i - 0.5) / steps) ** 2
            pts.append((pts[-1][0] + math.cos(a) * length / steps, pts[-1][1] + math.sin(a) * length / steps))
        spines.append(np.array(pts))
    broad, blunt, core = 0.27, 0.085, 0.36

    def body(p):
        """Over each point of p (n x 2): the animal's height there, how far
        along the nearest arm it is, how near that arm's middle, and
        whether it is inside the animal at all."""
        n = len(p)
        index = np.arange(n)
        total = np.zeros(n)
        along, middle = np.zeros(n), np.full(n, -1.0)
        for pts in spines:
            a, ab = pts[:-1], pts[1:] - pts[:-1]
            t = np.clip(((p[:, None, :] - a[None]) * ab[None]).sum(-1) / (ab * ab).sum(-1)[None], 0.0, 1.0)
            dist = np.linalg.norm(p[:, None, :] - (a[None] + t[..., None] * ab[None]), axis=-1)
            s = (np.arange(steps)[None] + t) / steps
            inside = 1.0 - dist / (broad * (1.0 - s) + blunt * s)
            best = inside.argmax(axis=1)
            m, sb = inside[index, best], s[index, best]
            # Round across (half an ellipse), lower towards the tip.
            h = 0.20 * (1.0 - 0.52 * sb) * np.sqrt(np.clip(1.0 - (1.0 - np.clip(m, 0.0, 1.0)) ** 2, 0.0, 1.0))
            total += h ** 4
            nearer = m > middle
            along, middle = np.where(nearer, sb, along), np.where(nearer, m, middle)
        r = np.linalg.norm(p, axis=1)
        dome = 0.235 * np.sqrt(np.clip(1.0 - (r / core) ** 2, 0.0, 1.0))
        height = (total + dome ** 4) ** 0.25
        return height, along, np.clip(middle, 0.0, 1.0), (middle > 0.0) | (r < core)

    # The outline: walk out from the centre along every direction until
    # the animal ends.
    thetas = np.arange(around) * (TAU / around)
    reach = np.linspace(0.0, 1.5, 400)
    rays = np.stack([np.outer(np.cos(thetas), reach).ravel(), np.outer(np.sin(thetas), reach).ravel()], axis=1)
    _, _, _, inside = body(rays)
    edge = reach[np.argmin(inside.reshape(around, -1), axis=1) - 1]
    edge = (np.roll(edge, 1) + 2.0 * edge + np.roll(edge, -1)) / 4.0

    # Rings from the centre to that outline, closer together near it,
    # where the body turns down to the sand.
    rho = 1.0 - (1.0 - np.arange(1, rings + 1) / rings) ** 1.7
    radius = np.outer(rho, edge)
    points = np.stack([(radius * np.cos(thetas)[None]).ravel(), (radius * np.sin(thetas)[None]).ravel()], axis=1)
    height, along, middle, _ = body(points)
    height = height + 0.05 * along ** 4 * middle
    height.reshape(rings, around)[-1, :] = 0.0
    spread = np.clip(1.0 - np.linalg.norm(points, axis=1) / core, 0.0, 1.0)

    verts = [(0.0, 0.0, 0.235)] + [(float(x), float(y), float(z)) for (x, y), z in zip(points, height)]
    faces = [(0, 1 + i, 1 + (i + 1) % around) for i in range(around)]
    for j in range(rings - 1):
        for i in range(around):
            a, b = 1 + j * around + i, 1 + j * around + (i + 1) % around
            faces.append((a, a + around, b + around, b))
    mesh = mesh_data(name, verts, faces, mats)
    paint(mesh, "ridge", [1.0] + [float(v) for v in middle])
    paint(mesh, "out", [0.0] + [float(v) for v in along])
    paint(mesh, "disc", [1.0] + [float(v) for v in spread])
    return mesh


def starfish_material(name, color, pale, dark):
    """Sea-star skin: small pale knobs all over it, a row of larger ones
    down the middle of every arm, the sieve plate (a pale button, off
    centre on the disc) and a darker cast between the arms."""
    mat = material(name, color, roughness=0.62, subsurface_weight=0.25, subsurface_radius=(0.5, 0.25, 0.1), subsurface_scale=0.03)
    tree = mat.node_tree
    shader = principled(mat)
    ridge, out, disc = attribute(tree, "ridge"), attribute(tree, "out"), attribute(tree, "disc")
    coords = tree.nodes.new("ShaderNodeTexCoord")
    knobs = tree.nodes.new("ShaderNodeTexVoronoi")
    knobs.inputs["Scale"].default_value = 38.0
    tree.links.new(coords.outputs["Object"], knobs.inputs["Vector"])
    dot = remap(tree, knobs.outputs["Distance"], 0.10, 0.26, 1.0, 0.0)
    # The row along each arm: beads on the midline, closer set than the rest.
    beads = remap(tree, math_node(tree, "SINE", math_node(tree, "MULTIPLY", out, TAU * 15.0)), 0.1, 0.75, 0.0, 1.0)
    row = math_node(tree, "MULTIPLY", beads, math_node(tree, "MULTIPLY", remap(tree, ridge, 0.80, 0.94, 0.0, 1.0), remap(tree, out, 0.06, 0.14, 0.0, 1.0)))
    # The sieve plate.
    x, y = coordinate(tree, "X"), coordinate(tree, "Y")
    dx, dy = math_node(tree, "SUBTRACT", x, 0.115), math_node(tree, "SUBTRACT", y, 0.075)
    away = math_node(tree, "SQRT", math_node(tree, "ADD", math_node(tree, "MULTIPLY", dx, dx), math_node(tree, "MULTIPLY", dy, dy)))
    plate = remap(tree, away, 0.03, 0.045, 1.0, 0.0)
    marks = math_node(tree, "MAXIMUM", math_node(tree, "MAXIMUM", math_node(tree, "MULTIPLY", dot, 0.75), row), plate)
    # Deeper colour where the arms meet and round the edge of the disc.
    shade = math_node(tree, "MULTIPLY", remap(tree, ridge, 0.0, 0.5, 0.6, 0.0), remap(tree, out, 0.0, 0.5, 1.0, 0.3))
    # (Not on the disc itself: there the arms have not yet parted.)
    shade = math_node(tree, "MULTIPLY", shade, remap(tree, disc, 0.0, 0.3, 1.0, 0.0))
    tree.links.new(mix_color(tree, marks, mix_color(tree, shade, color, dark), pale), shader.inputs["Base Color"])
    relief = tree.nodes.new("ShaderNodeBump")
    relief.inputs["Strength"].default_value = 0.9
    relief.inputs["Distance"].default_value = 0.02
    tree.links.new(marks, relief.inputs["Height"])
    tree.links.new(relief.outputs["Normal"], shader.inputs["Normal"])
    return mat


def scallop(name, mats=(), ribs=15, rows=30, cols=150):
    """Mesh data for one valve of a scallop, hinge at the origin, one unit
    to the far edge along +Y: a ribbed dome with a scalloped rim and the
    two ears beside the hinge. Carries `rib` (1 on a ridge, 0 in a furrow)
    and `grow` (0 at the hinge, 1 at the rim)."""
    verts, faces, rib_values, grow = [], [], [], []
    spread = math.radians(74.0)
    for j in range(rows + 1):
        g = j / rows
        r = 0.06 + 0.94 * g
        for i in range(cols + 1):
            u = -1.0 + 2.0 * i / cols
            theta = spread * u
            wave = math.cos(math.pi * ribs * u)
            # Ribs are born at the hinge and widen with the shell.
            relief = 0.5 + 0.5 * wave
            reach = r * (1.0 + 0.03 * wave * g) * (1.0 - 0.10 * abs(u) ** 3)
            dome = 0.26 * math.sin(math.pi * min(1.0, g * 1.08)) ** 0.75 * (0.55 + 0.45 * math.cos(theta * 1.1))
            verts.append((reach * math.sin(theta), reach * math.cos(theta), dome + 0.030 * relief * g ** 0.6))
            rib_values.append(relief)
            grow.append(g)
    for j in range(rows):
        for i in range(cols):
            a = j * (cols + 1) + i
            faces.append((a, a + 1, a + cols + 2, a + cols + 1))
    # The ears: two flat wings either side of the hinge.
    for side in (-1.0, 1.0):
        start = len(verts)
        for x, y, z in ((0.0, -0.02, 0.012), (side * 0.36, -0.02, 0.012), (side * 0.40, 0.14, 0.02), (side * 0.30, 0.30, 0.04), (0.0, 0.30, 0.05)):
            verts.append((x, y, z))
            rib_values.append(0.5)
            grow.append(0.25)
        faces.append(tuple(range(start, start + 5)) if side > 0 else tuple(reversed(range(start, start + 5))))
    mesh = mesh_data(name, verts, faces, mats)
    paint(mesh, "rib", rib_values)
    paint(mesh, "grow", grow)
    return mesh


def shell_material(name, inner, rim, band, across="grow", along="rib", bands=22.0, gloss=0.5):
    """What shells are made of: colour that deepens from where the shell
    began to its growing edge, laid down in bands as it grew, paler on the
    ridges, with a polish on it."""
    mat = material(name, rim, roughness=0.3, coat_weight=gloss, coat_roughness=0.12)
    tree = mat.node_tree
    grown, ridged = attribute(tree, across), attribute(tree, along)
    ramp = color_ramp(tree, [(0.0, inner), (0.6, rim), (1.0, band)])
    tree.links.new(grown, ramp.inputs[0])
    stripes = remap(tree, math_node(tree, "SINE", math_node(tree, "MULTIPLY", grown, bands * TAU)), -1.0, 1.0, 0.0, 0.5)
    stripes = math_node(tree, "MULTIPLY", stripes, remap(tree, grown, 0.1, 0.5, 0.2, 1.0))
    banded = mix_color(tree, stripes, ramp.outputs["Color"], band)
    tree.links.new(mix_color(tree, remap(tree, ridged, 0.5, 1.0, 0.0, 0.45), banded, "#fff8ee"), principled(mat).inputs["Base Color"])
    return mat


def spiral_shell(name, mats=(), turns=3.4, growth=2.1, fat=0.62, rise=0.5, segments=20, per_turn=44):
    """Mesh data for a snail's shell, lying mouth outwards with its point
    up: a tube that widens by `growth` every turn as it winds outwards
    from the point, one unit from the axis at the mouth. `fat` is the
    tube's thickness against its distance from the axis, `rise` the
    height of the spire. Carries `grow` (point to mouth) and `rib`
    (around the tube)."""
    total = turns * TAU
    rate = math.log(growth) / TAU
    count = int(turns * per_turn)
    verts, faces, grow, rib = [], [], [], []
    for i in range(count + 1):
        t = total * i / count
        rho = math.exp(rate * (t - total))
        # The lip of the mouth flares a little.
        tube = fat * rho * (1.0 + 0.12 * max(0.0, (i / count - 0.94) / 0.06))
        centre = Vector((rho * math.cos(t), rho * math.sin(t), rise * (1.0 - rho)))
        radial = Vector((math.cos(t), math.sin(t), 0.0))
        for k in range(segments):
            phi = TAU * k / segments
            verts.append(centre + radial * (tube * math.cos(phi)) + Vector((0.0, 0.0, tube * math.sin(phi))))
            grow.append(i / count)
            rib.append(0.5 + 0.5 * math.cos(3.0 * phi))
    for i in range(count):
        for k in range(segments):
            a, b = i * segments + k, i * segments + (k + 1) % segments
            faces.append((a, b, b + segments, a + segments))
    mouth = len(verts)
    last = count * segments
    centre = sum((Vector(verts[last + k]) for k in range(segments)), Vector()) / segments
    behind = Vector((-math.sin(total), math.cos(total), 0.0))
    verts.append(centre - behind * (0.5 * fat))
    grow.append(1.0)
    rib.append(0.0)
    for k in range(segments):
        faces.append((last + k, last + (k + 1) % segments, mouth))
    mesh = mesh_data(name, verts, faces, mats)
    paint(mesh, "grow", grow)
    paint(mesh, "rib", rib)
    return mesh


def urchin(location, size, body, spine, spines=150, seed=0):
    """A sea urchin: a low dome bristling with spines, the longest round
    its middle. Returns its parent."""
    rng = random.Random(seed)
    group = empty(location, (0.0, 0.0, rng.uniform(0.0, TAU)), size, name="Urchin")
    test = lathe("UrchinBody", [(0.0, 0.62)] + [(math.sin(a) * 1.0, 0.62 * math.cos(a)) for a in [math.pi * k / 16 for k in range(1, 14)]], 28, None, (body,))
    instance(test, parent=group)
    paths = []
    for k in range(spines):
        # Evenly over the dome (a sunflower's spiral), a few lost to chance.
        up = 1.0 - (k + 0.5) / spines * 1.25
        if up < -0.2:
            break
        around = k * 2.399963
        flat = math.sqrt(max(0.0, 1.0 - up * up))
        direction = Vector((flat * math.cos(around), flat * math.sin(around), up)).normalized()
        direction = (direction + Vector((rng.uniform(-0.1, 0.1), rng.uniform(-0.1, 0.1), rng.uniform(-0.05, 0.05)))).normalized()
        root = Vector((direction.x, direction.y, direction.z * 0.62)) * 0.97
        length = rng.uniform(0.55, 0.95) * (0.65 + 0.35 * flat)
        paths.append([root, root + direction * (length * 0.5), root + direction * length])
    quills = tubes("UrchinSpines", paths, 0.034, spine, taper=lambda t: 1.0 - 0.85 * t, sides=2)
    quills.parent = group
    return group


def tube_mesh(name, paths, radii, taper=None, sides=6, mats=(), spans=None):
    """Mesh data for round, tapering, blunt-ended tubes along `paths`, one
    radius per path. Unlike `kit.tubes` this is a mesh, and it carries
    `along` (0 at the root, 1 at the tip) for its material. `spans` gives
    each path its own two ends of `along`: the twigs of a coral can run 0
    to 1 while the boughs they grow from stay at 0."""
    verts, faces, along = [], [], []
    for index, (path, radius) in enumerate(zip(paths, radii)):
        low, high = spans[index] if spans is not None else (0.0, 1.0)
        pts = [Vector(p) for p in path]
        n = len(pts)
        start = len(verts)
        for i, p in enumerate(pts):
            t = i / (n - 1)
            tangent = (pts[min(i + 1, n - 1)] - pts[max(i - 1, 0)]).normalized()
            side = tangent.cross(Vector((0.0, 0.0, 1.0)))
            if side.length < 1e-4:
                side = tangent.cross(Vector((1.0, 0.0, 0.0)))
            side.normalize()
            other = tangent.cross(side)
            r = radius * (taper(t) if taper is not None else 1.0)
            for k in range(sides):
                phi = TAU * k / sides
                verts.append(p + side * (r * math.cos(phi)) + other * (r * math.sin(phi)))
                along.append(low + (high - low) * t)
        # A rounded end, a little past the last ring.
        end = (pts[-1] - pts[-2]).normalized()
        tip = len(verts)
        verts.append(pts[-1] + end * (radius * (taper(1.0) if taper is not None else 1.0) * 0.9))
        along.append(high)
        for i in range(n - 1):
            for k in range(sides):
                a, b = start + i * sides + k, start + i * sides + (k + 1) % sides
                faces.append((a, b, b + sides, a + sides))
        last = start + (n - 1) * sides
        for k in range(sides):
            faces.append((last + k, last + (k + 1) % sides, tip))
    mesh = mesh_data(name, verts, faces, mats)
    paint(mesh, "along", along)
    return mesh


def anemone(location, size, column, disc, arm, mouth, seed=0):
    """A sea anemone, open: a short column gripping the rock, the flat
    oral disc on top of it with the slit of the mouth in the middle, and
    round the disc the tentacles, in the whorls anemones grow them in
    (twelve, twelve, twenty-four, forty-eight): the inner ones stand, the
    outer ones reach out and droop over the column. Every tentacle is
    thick at the root and tapers to a blunt tip. `arm` reads `along`
    (root to tip). Returns the parent of all its parts.
    """
    rng = random.Random(seed)
    group = empty(location, (0.0, 0.0, rng.uniform(0.0, TAU)), size, name="Anemone")
    top = 0.56
    stalk = lathe("AnemoneColumn", [(0.0, 0.0), (0.72, 0.0), (0.70, 0.05), (0.58, 0.16), (0.56, 0.40), (0.62, 0.50), (0.66, top), (0.0, top)], 40, None, (column,))
    instance(stalk, parent=group)
    plate = lathe("AnemoneDisc", [(0.0, top + 0.035), (0.05, top + 0.04), (0.09, top + 0.02), (0.22, top + 0.004), (0.5, top + 0.006), (0.66, top + 0.012)], 48, None, (disc,))
    instance(plate, parent=group)
    lips = lathe("AnemoneMouth", [(0.0, 0.05), (0.6, 0.04), (1.0, 0.0)], 24, None, (mouth,))
    instance(lips, (0.0, 0.0, top + 0.012), scale=(0.105, 0.04, 0.5), parent=group)

    paths, radii = [], []
    #        count  root  length  thick  lean (0 standing, 1 lying out)
    for whorl, (count, root, length, thick, lean) in enumerate([(12, 0.27, 0.58, 0.066, 0.12), (12, 0.38, 0.60, 0.064, 0.34),
                                                                (24, 0.50, 0.56, 0.058, 0.60), (48, 0.61, 0.50, 0.050, 0.90)]):
        for k in range(count):
            # Each whorl stands in the gaps of the one inside it.
            around = TAU * (k + 0.5 * (whorl % 2)) / count + rng.uniform(-0.05, 0.05)
            reach = length * rng.uniform(0.85, 1.15)
            tilt = math.radians(12.0 + 62.0 * lean + rng.uniform(-8.0, 8.0))
            droop = math.radians(rng.uniform(20.0, 55.0) * (0.4 + lean))
            sway, phase = rng.uniform(-0.25, 0.25), rng.uniform(0.0, TAU)
            out = Vector((math.cos(around), math.sin(around), 0.0))
            sideways = Vector((-math.sin(around), math.cos(around), 0.0))
            p = out * root + Vector((0.0, 0.0, top))
            path = [p.copy()]
            for j in range(1, 10):
                f = j / 9
                angle = tilt + droop * f * f
                p = p + (out * math.sin(angle) + Vector((0.0, 0.0, math.cos(angle)))) * (reach / 9)
                path.append(p + sideways * (sway * reach * f * math.sin(2.2 * f + phase)))
            paths.append(path)
            radii.append(thick * rng.uniform(0.9, 1.1))
    arms = tube_mesh("AnemoneArms", paths, radii, taper=lambda t: 1.0 - 0.52 * t ** 1.3, sides=7, mats=(arm,))
    instance(arms, parent=group)
    return group


# --- The reef -------------------------------------------------------------------
# Corals and sponges, each about one unit tall or wide, to be scaled and
# stood on rock. Their colours are the ones they have by daylight at ten
# metres: tans, olives, mustard and rust, with a little purple.

def rock_radius(direction, seed, rough=0.2):
    """How far the surface of a reef rock is from its middle, looking out
    along `direction` (a unit vector). The rock's mesh is made with this,
    and things are stood on the rock with it."""
    p = Vector(direction) * 1.3 + Vector((seed * 3.7, seed * 1.3, seed * 2.1))
    return 1.0 + rough * noise.fractal(p, 1.0, 2.0, 5)


def reef_rock(name, mat, seed=0, rough=0.2):
    """Mesh data for a boulder of old coral rock, about two units across."""
    mesh = ball_data(name, 5, mat)
    for v in mesh.vertices:
        d = v.co.normalized()
        v.co = d * rock_radius(d, seed, rough)
    return mesh


def on_rock(centre, size, seed, direction, rough=0.2):
    """The point on a rock (made by `reef_rock`, at `centre`, scaled by
    `size`) that lies in `direction` from its middle."""
    d = Vector(direction).normalized()
    r = rock_radius(d, seed, rough)
    return Vector(centre) + Vector((d.x * size[0], d.y * size[1], d.z * size[2])) * r


def rock_material(name, stone="#8d8474", patches=("#9c7f88", "#5f6a3e", "#b0703c")):
    """Old reef rock: pitted limestone, most of it grown over with crusts:
    the mauve of coralline algae, olive turf, a little orange sponge."""
    mat = material(name, stone, roughness=0.9)
    tree = mat.node_tree
    coords = tree.nodes.new("ShaderNodeTexCoord")
    colour = None
    for index, (tint, scale, low) in enumerate(zip(patches, (1.6, 2.7, 4.6), (0.48, 0.52, 0.60))):
        spread = tree.nodes.new("ShaderNodeTexNoise")
        spread.inputs["Scale"].default_value = scale
        spread.inputs["Detail"].default_value = 6.0
        spread.inputs["Roughness"].default_value = 0.65
        place = tree.nodes.new("ShaderNodeMapping")
        place.inputs["Location"].default_value = (index * 5.3, index * 2.1, index * 3.7)
        tree.links.new(coords.outputs["Object"], place.inputs["Vector"])
        tree.links.new(place.outputs[0], spread.inputs["Vector"])
        colour = mix_color(tree, remap(tree, spread.outputs[0], low, low + 0.06, 0.0, 0.85), colour if colour is not None else stone, tint)
    pits = tree.nodes.new("ShaderNodeTexVoronoi")
    pits.inputs["Scale"].default_value = 14.0
    tree.links.new(coords.outputs["Object"], pits.inputs["Vector"])
    grain = tree.nodes.new("ShaderNodeTexNoise")
    grain.inputs["Scale"].default_value = 30.0
    grain.inputs["Detail"].default_value = 5.0
    tree.links.new(coords.outputs["Object"], grain.inputs["Vector"])
    tone = tree.nodes.new("ShaderNodeHueSaturation")
    tree.links.new(colour, tone.inputs["Color"])
    tree.links.new(math_node(tree, "MULTIPLY", remap(tree, pits.outputs["Distance"], 0.0, 0.35, 0.62, 1.05), remap(tree, grain.outputs[0], 0.3, 0.7, 0.85, 1.12)), tone.inputs["Value"])
    tree.links.new(tone.outputs["Color"], principled(mat).inputs["Base Color"])
    relief = tree.nodes.new("ShaderNodeBump")
    relief.inputs["Strength"].default_value = 0.9
    relief.inputs["Distance"].default_value = 0.06
    tree.links.new(math_node(tree, "ADD", pits.outputs["Distance"], math_node(tree, "MULTIPLY", grain.outputs[0], 0.5)), relief.inputs["Height"])
    tree.links.new(relief.outputs["Normal"], principled(mat).inputs["Normal"])
    return mat


def coral_skin(name, base, tip, polyps=70.0, tips="along", lo=0.0, hi=1.0, rough=0.78):
    """Living coral: a thin skin of polyps over stone. The colour runs
    from `base` to the paler `tip` where it is growing: along the `along`
    attribute of a branching coral, or with tips="rim" outwards from the
    middle of a plate (between the radii `lo` and `hi`), or with
    tips="top" upwards. Mottled, no two colonies quite the same shade,
    and pebbled all over with the cups the polyps sit in."""
    mat = material(name, base, roughness=rough, subsurface_weight=0.1, subsurface_radius=(0.5, 0.3, 0.2), subsurface_scale=0.04)
    tree = mat.node_tree
    shader = principled(mat)
    coords = tree.nodes.new("ShaderNodeTexCoord")
    if tips == "along":
        growing = math_node(tree, "POWER", attribute(tree, "along"), 1.5)
    elif tips == "rim":
        x, y = coordinate(tree, "X"), coordinate(tree, "Y")
        growing = remap(tree, math_node(tree, "SQRT", math_node(tree, "ADD", math_node(tree, "MULTIPLY", x, x), math_node(tree, "MULTIPLY", y, y))), lo, hi)
    else:
        growing = remap(tree, coordinate(tree, "Z"), lo, hi)
    colour = mix_color(tree, growing, base, tip)
    blotch = tree.nodes.new("ShaderNodeTexNoise")
    blotch.inputs["Scale"].default_value = 4.0
    blotch.inputs["Detail"].default_value = 4.0
    tree.links.new(coords.outputs["Object"], blotch.inputs["Vector"])
    cups = tree.nodes.new("ShaderNodeTexVoronoi")
    cups.inputs["Scale"].default_value = polyps
    tree.links.new(coords.outputs["Object"], cups.inputs["Vector"])
    being = tree.nodes.new("ShaderNodeObjectInfo")
    tone = tree.nodes.new("ShaderNodeHueSaturation")
    tree.links.new(colour, tone.inputs["Color"])
    tree.links.new(remap(tree, being.outputs["Random"], 0.0, 1.0, 0.47, 0.53), tone.inputs["Hue"])
    tree.links.new(math_node(tree, "MULTIPLY", math_node(tree, "MULTIPLY", remap(tree, blotch.outputs[0], 0.3, 0.7, 0.8, 1.14), remap(tree, cups.outputs["Distance"], 0.0, 0.4, 1.12, 0.92)),
                             remap(tree, being.outputs["Random"], 0.0, 1.0, 0.86, 1.1)), tone.inputs["Value"])
    tree.links.new(tone.outputs["Color"], shader.inputs["Base Color"])
    relief = tree.nodes.new("ShaderNodeBump")
    relief.inputs["Strength"].default_value = 0.5
    relief.inputs["Distance"].default_value = 0.012
    tree.links.new(cups.outputs["Distance"], relief.inputs["Height"])
    tree.links.new(relief.outputs["Normal"], shader.inputs["Normal"])
    return mat


def branching_coral(name, mats=(), seed=0, stems=5, levels=4, reach=0.40, thick=0.05, lean=0.7):
    """Mesh data for a staghorn thicket, about a unit tall: a few boughs
    leaning out from one foot, forking again and again, every fork
    turning back up towards the light, every twig ending blunt. Carries
    `along` (0 on the boughs, running to 1 along the last twigs)."""
    rng = random.Random(seed)
    paths, radii, spans = [], [], []

    def grow(start, direction, length, radius, level):
        middle = start + direction * (length * 0.5)
        bent = (direction + Vector((rng.uniform(-0.25, 0.25), rng.uniform(-0.25, 0.25), 0.3))).normalized()
        end = middle + bent * (length * 0.5)
        paths.append(smooth_path([start, middle, end], 3))
        radii.append(radius)
        spans.append((0.0, 1.0) if level == 0 else (0.0, 0.0))
        if level == 0:
            return
        for _ in range(2 if rng.random() < 0.7 else 3):
            axis = Quaternion(bent, rng.uniform(0.0, TAU)) @ bent.orthogonal().normalized()
            child = Quaternion(axis, rng.uniform(0.35, 0.8)) @ bent
            grow(end, (child + Vector((0.0, 0.0, 0.35))).normalized(), length * rng.uniform(0.68, 0.9), radius * 0.84, level - 1)

    for k in range(stems):
        a = TAU * k / stems + rng.uniform(-0.4, 0.4)
        grow(Vector((0.08 * math.cos(a), 0.08 * math.sin(a), -0.05)), Vector((math.cos(a) * lean, math.sin(a) * lean, 1.0)).normalized(),
             reach * rng.uniform(0.8, 1.1), thick, levels)
    return tube_mesh(name, paths, radii, sides=8, mats=mats, spans=spans)


def sea_fan(name, mats=(), seed=0, levels=8):
    """Mesh data for a sea fan, about a unit tall, flat in its own XZ
    plane: one stem dividing in two, and in two again, finer each time,
    until it is a lace of twigs. (A fan grows across the current, to
    sieve it.) Carries `along`, from the foot to the outermost twigs."""
    rng = random.Random(seed)
    paths, radii, spans = [], [], []

    def grow(start, angle, length, radius, level):
        bend, p, points = rng.uniform(-0.14, 0.14), start, [start]
        for j in range(3):
            a = angle + bend * (j + 1) / 3
            p = p + Vector((math.sin(a), rng.uniform(-0.012, 0.012), math.cos(a))) * (length / 3)
            points.append(p)
        paths.append(points)
        radii.append(radius)
        spans.append((1.0 - (level + 1) / (levels + 1), 1.0 - level / (levels + 1)))
        if level == 0:
            return
        split, tilt = rng.uniform(0.26, 0.48), rng.uniform(-0.1, 0.1)
        for sign in (-1.0, 1.0):
            if level < levels - 2 and rng.random() < 0.07:
                continue
            child = max(-1.3, min(1.3, angle + sign * split + tilt)) * 0.96
            grow(p, child, length * rng.uniform(0.74, 0.9), max(radius * 0.8, 0.0055), level - 1)

    grow(Vector((0.0, 0.0, -0.03)), rng.uniform(-0.1, 0.1), 0.2, 0.028, levels)
    return tube_mesh(name, paths, radii, sides=5, mats=mats, spans=spans)


def table_coral(name, mats=(), seed=0):
    """Mesh data for a table coral: a wide, shallow dish on a short foot,
    its edge wandering in and out. One unit from the middle to the rim."""
    rng = random.Random(seed)
    a, b, c = (rng.uniform(0.0, TAU) for _ in range(3))
    profile = [(0.0, 0.035), (0.25, 0.04), (0.55, 0.05), (0.82, 0.07), (0.96, 0.085), (1.0, 0.07), (0.96, 0.045), (0.75, 0.0),
               (0.45, -0.05), (0.2, -0.11), (0.11, -0.3), (0.13, -0.55), (0.0, -0.55)]

    def outline(u, phi):
        # (Only the dish is lopsided; the foot under it is round.)
        dish = min(1.0, max(0.0, (0.72 - u) * 5.0))
        return 1.0 + dish * (0.10 * math.sin(2.0 * phi + a) + 0.07 * math.sin(3.0 * phi + b) + 0.035 * math.sin(7.0 * phi + c))

    return lathe(name, profile, 72, outline, mats)


def brain_coral_material(name, ridge="#8f8a52", groove="#4f6a35"):
    """A brain coral's surface: ridges winding between grooves, the maze
    that gives it its name."""
    mat = material(name, ridge, roughness=0.7, subsurface_weight=0.1, subsurface_radius=(0.5, 0.3, 0.2), subsurface_scale=0.04)
    tree = mat.node_tree
    coords = tree.nodes.new("ShaderNodeTexCoord")
    wander = tree.nodes.new("ShaderNodeTexNoise")
    wander.inputs["Scale"].default_value = 2.0
    wander.inputs["Detail"].default_value = 1.5
    wander.inputs["Distortion"].default_value = 0.9
    tree.links.new(coords.outputs["Object"], wander.inputs["Vector"])
    # Lines of equal noise are closed, wandering loops: so are these ridges.
    maze = math_node(tree, "ABSOLUTE", math_node(tree, "SINE", math_node(tree, "MULTIPLY", wander.outputs[0], 70.0)))
    being = tree.nodes.new("ShaderNodeObjectInfo")
    tone = tree.nodes.new("ShaderNodeHueSaturation")
    tree.links.new(mix_color(tree, remap(tree, maze, 0.15, 0.6), groove, ridge), tone.inputs["Color"])
    tree.links.new(remap(tree, being.outputs["Random"], 0.0, 1.0, 0.46, 0.54), tone.inputs["Hue"])
    tree.links.new(remap(tree, being.outputs["Random"], 0.0, 1.0, 0.85, 1.1), tone.inputs["Value"])
    tree.links.new(tone.outputs["Color"], principled(mat).inputs["Base Color"])
    relief = tree.nodes.new("ShaderNodeBump")
    relief.inputs["Strength"].default_value = 0.8
    relief.inputs["Distance"].default_value = 0.035
    tree.links.new(math_node(tree, "POWER", maze, 0.6), relief.inputs["Height"])
    tree.links.new(relief.outputs["Normal"], principled(mat).inputs["Normal"])
    return mat


def tube_sponge(name, skin, hollow, seed=0, flare=1.0):
    """Mesh data for one tube of a sponge, a unit tall: a thick-walled
    chimney, wider at the top, with a rounded lip and a dark inside.
    `flare` above 1 opens it into a vase."""
    rng = random.Random(seed)
    a, b = rng.uniform(0.0, TAU), rng.uniform(0.0, TAU)
    r = 0.2 * flare
    profile = [(0.0, 0.0), (r * 0.62, 0.0), (r * 0.7, 0.3), (r * 0.85, 0.7), (r * 0.97, 0.93), (r, 0.985), (r * 0.94, 1.0), (r * 0.82, 0.985),
               (r * 0.72, 0.9), (r * 0.6, 0.6), (r * 0.45, 0.35), (0.0, 0.3)]

    def lumpy(u, phi):
        return 1.0 + 0.07 * math.sin(3.0 * phi + a + 4.0 * u) + 0.04 * math.sin(7.0 * phi + b)

    mesh = lathe(name, profile, 32, lumpy, (skin, hollow))
    # (From the lip inwards the faces belong to the inside.)
    for polygon in mesh.polygons:
        if sum(mesh.vertices[v].co.z for v in polygon.vertices) / len(polygon.vertices) > 0.2 and polygon.index >= 32 * 6:
            polygon.material_index = 1
    return mesh


def sea_whips(name, mats=(), seed=0, count=7):
    """Mesh data for a clump of sea whips, a unit tall: thin rods from
    one foot, each leaning its own way and swaying a little."""
    rng = random.Random(seed)
    paths, radii = [], []
    for k in range(count):
        a, lean, height = TAU * k / count + rng.uniform(-0.4, 0.4), rng.uniform(0.08, 0.3), rng.uniform(0.6, 1.0)
        phase, sway = rng.uniform(0.0, TAU), rng.uniform(0.03, 0.08)
        paths.append([Vector((math.cos(a) * (0.03 + lean * t * t * height) + sway * math.sin(3.0 * t + phase) * t,
                              math.sin(a) * (0.03 + lean * t * t * height) + sway * math.cos(2.4 * t + phase) * t, t * height))
                      for t in (j / 14 for j in range(15))])
        radii.append(rng.uniform(0.016, 0.024))
    return tube_mesh(name, paths, radii, taper=lambda t: 1.0 - 0.35 * t, sides=6, mats=mats)
