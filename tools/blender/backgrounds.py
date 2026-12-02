"""Render Heartkelp's 3D backgrounds with Blender.

Every scene is built from scratch in code: no .blend files, no textures,
no downloaded assets, so the pictures in assets/backgrounds/ can always be
regenerated or restyled from here.

    blender --background --factory-startup --python tools/blender/backgrounds.py -- \
        [--scene NAME ...] [--draft] [--samples N] [--out DIR] [--keep-render | --from-kept]

Without --scene, every scene is rendered. --draft renders small and noisy
for a quick look. Final pictures are 1920x1200 WebP: they sit behind a
recording and scale up well. --keep-render leaves the linear render
beside the picture, and --from-kept finishes from one left there instead
of rendering again (for a painted sky, or the finishing itself, behind a
scene that takes long to render).

Composition: the recording covers the middle of the picture, so the things
worth looking at belong at the edges, all the way round (a tall canvas
only shows the middle strip). A field of things (bubbles, blocks,
sprinkles) still covers the whole picture; it only grows quieter towards
the middle.

Each picture is finished after it is rendered (see `kit.finish` and
GRADES below): glow around what is bright, highlights that roll off.
"""

import math
import os
import random
import sys

import bpy
from bpy_extras.object_utils import world_to_camera_view
from mathutils import Quaternion, Vector, noise

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from kit import (  # noqa: E402
    TAU, aim, area_light, backdrop, ball_data, bump, camera, capsule, caustics, color_ramp, coordinate, empty, facing,
    factor_output, finish, floor, fog, globe_data, glow, gradient, heart_outline, instance, lathe, material,
    math_node, mesh_data, mesh_object, mix_color, outline_prism, principled, ray, remap, reset, ribbon, rounded_box,
    see_through, sheet, sky_light, specks, sphere, sprite, srgb, star_outline, sun, surface, surface_of, torus,
    tubes, world,
)
from sea import attribute as sea_attribute  # noqa: E402
from sea import (  # noqa: E402
    anemone, brain_coral_material, branching_coral, coral_skin, fish_livery, fish_mesh, fish_school, jellyfish, kelp_blade,
    kelp_float, kelp_material, on_rock, reef_rock, rock_material, scallop, sea_fan, sea_whips, shell_material, spiral_shell,
    starfish, starfish_material, sunbeams, table_coral, tube_sponge, urchin, water,
)
from sky import (  # noqa: E402
    air, cloud, cloud_bank, cloud_material, cloud_noise, cratered, dusk_sky, gas_giant, giant_map, ocean_map, ocean_world, ring_material, starfield,
    weather, weather_map,
)


# --- Surfaces and still lifes ---------------------------------------------------
# Each scene function takes the scene and builds everything in it, camera
# included.

def dunes(scene):
    """Sand dunes at golden hour: sharp crests, one face lit, one in shade,
    the wind's ripples across them."""
    # A mauve sky fills the shadows, so they turn dusky rather than grey.
    world(scene, (0.70, 0.46, 0.62), 0.50)
    sand = material("Sand", (0.93, 0.56, 0.34), roughness=0.95, sheen_weight=0.4, sheen_roughness=0.5)
    # Ripples a hand's width apart, running across the wind, and grain.
    ripples = bump(sand, "wave", scale=5.5, strength=0.22, distance=0.03)
    ripples.inputs["Distortion"].default_value = 2.6
    ripples.inputs["Detail"].default_value = 2.0
    ripples.inputs["Detail Scale"].default_value = 1.4
    tree = sand.node_tree
    grain = tree.nodes.new("ShaderNodeTexNoise")
    grain.inputs["Scale"].default_value = 420.0
    coords = tree.nodes.new("ShaderNodeTexCoord")
    tree.links.new(coords.outputs["Object"], grain.inputs["Vector"])
    tone = tree.nodes.new("ShaderNodeHueSaturation")
    tone.inputs["Color"].default_value = (0.93, 0.56, 0.34, 1.0)
    tree.links.new(remap(tree, grain.outputs[0], 0.25, 0.75, 0.90, 1.10), tone.inputs["Value"])
    tree.links.new(tone.outputs["Color"], principled(sand).inputs["Base Color"])
    # The far dunes go soft and pink in the evening air.
    fog(sand, "#f3b9a4", 17.0, 46.0, 0.6)

    def height(x, y):
        # Crest lines wander so no two dunes run parallel.
        bend = 1.1 * math.sin(0.19 * x + 0.4) + 0.45 * math.sin(0.47 * x - 1.1)
        phase = 0.30 * y + bend
        # 1 - |sin| has a crease at each maximum: a knife-edge crest with a
        # rounded hollow between, which is what wind does to sand. (The
        # crease is rounded by a hair, or it shows the mesh.)
        dune = max(0.0, 1.0 - math.sqrt(math.sin(phase) ** 2 + 0.0025)) ** 1.25
        swell = 0.5 + 0.5 * math.sin(0.11 * x + 0.21 * y + 1.0)
        return 1.25 * dune * (0.65 + 0.35 * swell) + 0.03 * math.sin(2.7 * x + 0.9 * y)

    surface("Dunes", 22.0, 900, height, sand)
    sun((-9.0, -4.5, 2.6), 3.3, (1.0, 0.78, 0.58), angle=0.12)
    camera(scene, (0.0, -15.0, 9.0), (0.0, 1.5, 0.0), lens=44.0)


def silk(scene):
    """Deep kelp-green satin, gathered into folds and creases."""
    world(scene, (0.0, 0.035, 0.03), 1.0)
    satin = material(
        "Satin", (0.008, 0.27, 0.18), roughness=0.2, sheen_weight=0.6, sheen_roughness=0.3,
        sheen_tint=(0.35, 1.0, 0.75), anisotropic=0.35, coat_weight=0.2, coat_roughness=0.15,
    )
    # The weave: far too fine to see as threads, but it is what gives satin
    # its grain.
    weave = bump(satin, "wave", scale=160.0, strength=0.04, distance=0.002)
    weave.inputs["Distortion"].default_value = 0.4

    def pinch(a):
        """A crease: a narrow ridge with gentle slopes either side."""
        return 1.0 - math.sqrt(math.sin(a) ** 2 + 0.03)

    def height(x, y):
        u, v = (x + y) * 0.7071, (x - y) * 0.7071
        warp = 1.2 * math.sin(0.24 * v + 0.7) + 0.4 * math.sin(0.57 * v - 1.3)
        folds = 0.85 * math.sin(0.58 * u + warp) + 0.24 * math.sin(1.3 * u + 0.5 * warp + 1.0)
        # Creases riding on the big folds, sharper where the cloth gathers.
        gather = 0.5 + 0.5 * math.sin(0.31 * v + 0.9)
        creases = 0.30 * gather * pinch(1.05 * u + 0.8 * warp + 0.4) + 0.16 * (1.0 - gather) * pinch(1.7 * u - 0.35 * v + 1.0)
        return folds + creases + 0.03 * math.sin(4.3 * u + 1.1 * v)

    surface("Silk", 15.0, 760, height, satin)
    # Satin shows the shape of its light: small lamps draw a clean bright
    # line along every crest, one broad one fills the hollows.
    area_light((-9.0, -6.0, 8.0), (0.0, 0.0, 0.0), 1000.0, 4.5, (0.70, 1.0, 0.85))
    area_light((10.0, 7.0, 5.0), (0.0, 0.0, 0.0), 600.0, 4.0, (0.40, 0.90, 1.0))
    area_light((6.0, -10.0, 4.0), (0.0, 0.0, 0.0), 520.0, 3.5, (0.9, 1.0, 0.75))
    area_light((0.0, 0.0, 14.0), (0.0, 0.0, 0.0), 320.0, 16.0, (0.55, 0.95, 0.8))
    camera(scene, (0.0, -2.5, 16.0), (0.0, 0.0, 0.0), ortho=17.0)


def orbs(scene):
    """Marbles, pearls and beads on a pale table: glass with colour wound
    through it, clay, candy gloss, a little gold."""
    rng = random.Random(4)
    world(scene, srgb("#e9e4ff"), 0.55)
    table = material("Table", "#e6e0f5", roughness=0.7)
    gradient(table, [(0.0, "#ffcdb8"), (0.5, "#e2d6f8"), (1.0, "#bcc6ff")], "Y", -9.0, 9.0)
    bump(table, "noise", scale=260.0, strength=0.08, distance=0.004, detail=3.0)
    floor(table, size=80.0)
    cam = camera(scene, (0.0, -12.5, 17.5), (0.0, -0.6, 0.0), lens=55.0, fstop=1.1, focus=21.4)
    bpy.context.view_layer.update()

    palette = ["#5b6cf0", "#f55f9c", "#ff9a5c", "#7a4de0", "#58d6b4", "#ffd166", "#ff7fb6", "#8fb8ff"]

    def clay(color):
        m = material("Clay", color, roughness=0.78, sheen_weight=0.4, sheen_roughness=0.5)
        bump(m, "noise", scale=70.0, strength=0.12, distance=0.01, detail=3.0)
        return m

    def candy(color):
        return material("Candy", color, roughness=0.12, coat_weight=1.0, coat_roughness=0.04,
                        subsurface_weight=0.35, subsurface_radius=(0.5, 0.3, 0.3), subsurface_scale=0.08)

    def pearl(color):
        m = material("Pearl", color, roughness=0.26, coat_weight=1.0, coat_roughness=0.08, sheen_weight=0.5)
        sockets = principled(m).inputs
        if "Thin Film Thickness" in sockets:
            sockets["Thin Film Thickness"].default_value = 520.0
        return m

    def gold(color):
        return material("Gold", color, roughness=0.22, metallic=1.0)

    def speckled(color):
        m = material("Speckled", color, roughness=0.5, coat_weight=0.4, coat_roughness=0.2)
        tree = m.node_tree
        coords = tree.nodes.new("ShaderNodeTexCoord")
        chips = tree.nodes.new("ShaderNodeTexVoronoi")
        chips.inputs["Scale"].default_value = 9.0
        tree.links.new(coords.outputs["Object"], chips.inputs["Vector"])
        tree.links.new(mix_color(tree, remap(tree, chips.outputs["Distance"], 0.12, 0.2, 1.0, 0.0), color, chips.outputs["Color"]),
                       principled(m).inputs["Base Color"])
        return m

    glassy = material("MarbleGlass", "#ffffff", roughness=0.0, transmission_weight=1.0, ior=1.46)

    def marble(x, y, r, color, other):
        """A glass marble with a twist of colour inside it."""
        shell = sphere((x, y, r), r, glassy)
        # Its shadow would be black (no caustics); let the light through
        # and put a pool of its colour where the light would gather.
        shell.visible_shadow = False
        vane = material("Vane", color, roughness=0.35)
        gradient(vane, [(0.0, color), (0.5, "#ffffff"), (1.0, other)], "Z", -0.55, 0.55)
        turn, lean = rng.uniform(0.0, TAU), rng.uniform(-0.5, 0.5)
        for k in range(3):
            centers, sides, widths = [], [], []
            for j in range(40):
                f = j / 39
                z = -0.62 + 1.24 * f
                wind = TAU * (k / 3 + 0.55 * f)
                radius = 0.12 * math.sin(math.pi * f) + 0.02
                centers.append((radius * math.cos(wind), radius * math.sin(wind), z))
                sides.append((math.cos(wind), math.sin(wind), 0.0))
                widths.append(0.30 * math.sin(math.pi * f) ** 0.8 + 0.01)
            blade = instance(ribbon("Vane", centers, sides, widths, (vane,)), (x, y, r), (lean, 0.6, turn), r)
            blade.visible_shadow = False
        sprite((x + 0.55 * r, y - 0.45 * r, 0.02), 1.0 * r, color, 1.0, 0.5, 1.6, toward=(0.0, 0.0, 1.0))

    finishes = [clay, clay, candy, candy, pearl, speckled]
    placed = []

    def free(x, y, r, gap=0.06):
        return all(math.hypot(x - px, y - py) > r + pr + gap for px, py, pr in placed)

    def put(x, y, r, kind=None, color=None):
        placed.append((x, y, r))
        color = color or rng.choice(palette)
        if kind == "marble":
            marble(x, y, r, color, rng.choice(palette))
        else:
            sphere((x, y, r), r, (kind or rng.choice(finishes))(color))

    # The large ones, by hand: two clusters in opposite corners and a few
    # along the other edges.
    for x, y, r, kind, color in [
        (-6.3, 3.3, 1.5, pearl, "#f4eefc"), (-4.2, 4.6, 0.85, "marble", "#f55f9c"), (-7.6, 1.2, 0.7, clay, "#ff9a5c"),
        (5.2, -4.2, 1.55, candy, "#f55f9c"), (3.1, -5.2, 0.9, "marble", "#5b6cf0"), (6.9, -2.2, 0.72, clay, "#7a4de0"),
        (6.6, 3.9, 0.95, "marble", "#58d6b4"), (-5.6, -4.3, 1.0, speckled, "#fff3e4"), (-3.6, -5.6, 0.55, gold, "#f4c46a"),
        (4.6, 5.0, 0.5, gold, "#f0a58a"), (-7.9, -2.0, 0.6, candy, "#8fb8ff"), (7.9, 0.6, 0.5, pearl, "#ffe9f2"),
    ]:
        put(x, y, r, kind, color)
    # Then beads wherever there is room near the edge of the picture.
    tries = 0
    while len(placed) < 96 and tries < 20000:
        tries += 1
        x, y = rng.uniform(-10.5, 10.5), rng.uniform(-8.0, 8.5)
        sx, sy, _ = world_to_camera_view(scene, cam, Vector((x, y, 0.0)))
        edge = max(abs(sx - 0.5), abs(sy - 0.5)) * 2.0
        if edge > 1.04 or rng.random() > max(0.0, (edge - 0.5) / 0.5) ** 1.2:
            continue
        r = rng.choice((0.10, 0.13, 0.16, 0.2, 0.26, 0.34, 0.44, 0.56))
        if free(x, y, r):
            kind = rng.choice(finishes + [gold, "marble", "marble"]) if r > 0.2 else rng.choice((candy, pearl, gold, clay))
            put(x, y, r, kind, rng.choice(["#f4c46a", "#f0a58a", "#e9c9a0"]) if kind is gold else None)

    area_light((-10.0, 6.0, 13.0), (0.0, 0.0, 0.0), 2100.0, 8.0, "#fff3e6")
    area_light((8.0, -7.0, 6.0), (0.0, 0.0, 0.0), 420.0, 12.0, "#c4cdff")
    area_light((2.0, 10.0, 5.0), (0.0, 0.0, 0.5), 300.0, 8.0, "#ffd0e6")


def glass(scene):
    """Glass rings, lenses and beads on a dark floor, lit by coloured
    strips: every edge picks up a colour."""
    rng = random.Random(12)
    world(scene, (0.006, 0.006, 0.016), 1.0)
    ground = material("Floor", (0.035, 0.033, 0.06), roughness=0.32, coat_weight=0.4, coat_roughness=0.12)
    bump(ground, "noise", scale=180.0, strength=0.05, distance=0.003, detail=3.0)
    floor(ground, size=90.0)

    def crystal(film):
        m = material("Glass", (1.0, 1.0, 1.0), roughness=0.015, transmission_weight=1.0, ior=1.47)
        sockets = principled(m).inputs
        if "Thin Film Thickness" in sockets:
            # A film a few hundred nanometres thick on the glass: its
            # reflections come back in colour.
            sockets["Thin Film Thickness"].default_value = film
            sockets["Thin Film IOR"].default_value = 1.7
        return m

    kinds = [crystal(film) for film in (0.0, 380.0, 470.0, 560.0)]

    def pool(x, y, radius, color, strength=1.0):
        """Where glass gathers the light it lets through: a soft patch of
        colour on the floor beside it."""
        spot = sprite((x, y, 0.012 + 0.002 * rng.random()), radius, color, strength, 0.36, 2.4, toward=(0.0, 0.0, 1.0))
        spot.visible_glossy = False

    # Rings, largest in two opposite corners.
    for (x, y), major, minor, tilt, kind, tint in [
        ((-6.3, 3.3), 1.95, 0.52, 0.35, 1, "#ff3d9a"), ((6.2, -3.2), 2.2, 0.56, -0.3, 2, "#3da2ff"),
        ((-7.0, -4.2), 1.0, 0.3, 0.0, 3, "#8f6bff"), ((6.9, 4.1), 1.1, 0.32, 0.0, 1, "#ff9a3d"),
        ((-1.9, -5.3), 0.62, 0.2, 0.0, 2, "#6f7dff"), ((2.4, 5.2), 0.66, 0.2, 0.0, 3, "#ff6fb0"),
    ]:
        torus((x, y, minor + 0.02), major, minor, kinds[kind], rotation=(tilt * 0.12, tilt * 0.1, 0.0))
        pool(x * 0.82, y * 0.82, major * 1.7, tint, 0.9)
    # Beads: solid spheres, each a little lens.
    for x, y, r, kind, tint in [
        (-3.8, 4.7, 0.66, 0, "#ff5ab0"), (3.7, -4.8, 0.74, 0, "#4fb0ff"), (7.7, -0.3, 0.46, 2, "#58a8ff"), (-7.8, 0.7, 0.4, 1, "#ff62a8"),
        (4.9, 5.0, 0.32, 0, "#ffa04d"), (-4.7, -5.0, 0.34, 0, "#8a72ff"), (-8.0, 4.9, 0.3, 3, "#ff4fa0"), (8.1, -5.1, 0.28, 1, "#4f9dff"),
        (0.4, -5.6, 0.24, 0, "#7a7cff"), (-0.6, 5.6, 0.22, 0, "#ff7ab8"), (8.3, 2.1, 0.2, 0, "#ffa860"), (-8.4, -2.2, 0.22, 0, "#8f7aff"),
    ]:
        sphere((x, y, r), r, kinds[kind])
        pool(x * 0.90, y * 0.90, r * 2.6, tint, 1.3)
    # Lenses: thick discs with a domed top.
    dome = [(0.0, 0.34), (0.3, 0.32), (0.6, 0.26), (0.85, 0.16), (0.97, 0.06), (1.0, 0.0), (0.0, 0.0)]
    for x, y, size, kind, tint in [(-5.4, 0.3, 0.85, 2, "#ff4fa6"), (5.5, 1.3, 0.75, 3, "#52a6ff"), (1.9, -3.9, 0.5, 1, "#6f86ff"), (-2.6, 3.7, 0.55, 2, "#ff78b4")]:
        instance(lathe("Lens", dome, 72, None, (kinds[kind],)), (x, y, 0.01), scale=size)
        pool(x * 0.90, y * 0.90, size * 2.0, tint, 1.0)

    # Coloured strip lights, low and out of frame: they show up as streaks
    # through the glass and as sheen on the floor.
    area_light((-11.5, 6.5, 1.6), (-5.0, 3.0, 0.4), 12000.0, 8.0, (1.0, 0.18, 0.55), size_y=0.5)
    area_light((11.5, -6.5, 1.6), (5.0, -3.0, 0.4), 12000.0, 8.0, (0.15, 0.55, 1.0), size_y=0.5)
    area_light((-10.5, -7.5, 2.4), (-6.0, -4.0, 0.3), 5200.0, 5.0, (0.40, 0.28, 1.0), size_y=0.5)
    area_light((10.5, 7.5, 2.4), (6.0, 4.0, 0.3), 5200.0, 5.0, (1.0, 0.50, 0.18), size_y=0.5)
    area_light((0.0, 0.0, 12.0), (0.0, 0.0, 0.0), 260.0, 14.0, (0.7, 0.75, 1.0))
    camera(scene, (0.0, 0.0, 20.0), (0.0, 0.0, 0.0), ortho=16.4)


def blocks(scene):
    """A field of blocks from edge to edge, rising and falling like a slow
    wave, with a lit window here and there."""
    rng = random.Random(7)
    world(scene, (0.16, 0.18, 0.60), 0.45)
    floor(material("Floor", (0.03, 0.03, 0.14), roughness=0.8), size=160.0)

    def painted(color, roughness=0.55):
        m = material("Block", color, roughness=roughness, coat_weight=0.15, coat_roughness=0.3)
        bump(m, "noise", scale=90.0, strength=0.06, distance=0.004, detail=3.0)
        return m

    shades = [painted(c) for c in ("#2a2c9c", "#3a37bd", "#4d45d6", "#6355ea", "#7d6bf5", "#9a86fb")]
    accents = [painted("#ff7a5a", 0.5), painted("#ffb199", 0.5), painted("#f55f9c", 0.5)]
    lamp = glow("Lamp", "#ffcf96", 3.2)
    frost = material("Pearl", "#e4e0ff", roughness=0.18, coat_weight=1.0, coat_roughness=0.05)
    step = 1.25
    root2 = math.sqrt(2.0)
    for gx in range(-13, 14):
        for gy in range(-13, 14):
            x, y = gx * step, gy * step
            # Where the block lands in the picture: across, and up.
            across, up = (x + y) / root2, (y - x) / root2
            if abs(across) > 10.2 or up > 11.5 or up < -12.5:
                continue
            edge = min(1.0, max(abs(across) / 8.75, abs(up) / 7.9))
            # A long swell across the whole field, steeper towards the edges.
            swell = math.sin(0.34 * x + 0.9) * math.cos(0.29 * y - 0.5) + 0.6 * math.sin(0.21 * (x - y) + 2.0)
            h = 0.9 + (1.0 + 2.3 * edge ** 1.6) * (swell * 0.5 + 0.62) + rng.uniform(-0.14, 0.14)
            chance = rng.random()
            if chance < 0.022:
                mat = lamp
            elif chance < 0.045:
                mat = frost
            elif chance < 0.115:
                mat = rng.choice(accents)
            else:
                # Higher blocks catch more light and are painted lighter too.
                mat = shades[max(0, min(5, int((h - 0.9) / 0.75 + rng.uniform(-0.6, 0.6))))]
            rounded_box((x, y, h / 2.0), (step * 0.9, step * 0.9, h), mat, bevel=0.1)
    # The key sits on the camera's side, so the shadows fall back along the
    # rows; a cool fill opposite; and every lamp block lights its neighbours.
    area_light((4.0, -14.0, 13.0), (0.0, 0.0, 0.0), 4600.0, 11.0, (1.0, 0.90, 0.82))
    area_light((-9.0, 8.0, 7.0), (0.0, 0.0, 0.0), 900.0, 12.0, (0.50, 0.58, 1.0))
    camera(scene, (10.5, -10.5, 15.0), (0.0, 0.0, 0.9), ortho=17.5, fstop=0.8, focus=20.5)


def reef(scene):
    """Cut-paper waves in teal and coral, stacked up from two corners.
    Nothing else: the layers and the shadows between them are the picture."""
    world(scene, (0.02, 0.10, 0.14), 0.9)

    def paper(name, color):
        """Card: a tooth you can see when the light rakes across it, and
        fibres a shade lighter and darker."""
        m = material(name, color, roughness=0.85)
        tree = m.node_tree
        coords = tree.nodes.new("ShaderNodeTexCoord")
        fibre = tree.nodes.new("ShaderNodeTexNoise")
        fibre.inputs["Scale"].default_value = 60.0
        fibre.inputs["Detail"].default_value = 6.0
        tree.links.new(coords.outputs["Object"], fibre.inputs["Vector"])
        tone = tree.nodes.new("ShaderNodeHueSaturation")
        tone.inputs["Color"].default_value = (*srgb(color), 1.0)
        tree.links.new(remap(tree, fibre.outputs[0], 0.3, 0.7, 0.9, 1.1), tone.inputs["Value"])
        tree.links.new(tone.outputs["Color"], principled(m).inputs["Base Color"])
        tooth = tree.nodes.new("ShaderNodeBump")
        tooth.inputs["Strength"].default_value = 0.25
        tooth.inputs["Distance"].default_value = 0.01
        tree.links.new(fibre.outputs[0], tooth.inputs["Height"])
        tree.links.new(tooth.outputs["Normal"], principled(m).inputs["Normal"])
        return m

    floor(paper("Base", (0.012, 0.13, 0.20)), size=80.0)

    def wave(offset, phase, swell=1.0):
        return lambda u: offset + swell * (0.95 * math.sin(0.36 * u + phase) + 0.35 * math.sin(0.83 * u + 2.3 * phase))

    # Rising from the bottom-left: each sheet smaller and warmer.
    lower = [
        ((0.015, 0.21, 0.28), 1.6), ((0.02, 0.33, 0.36), -0.3), ((0.03, 0.47, 0.43), -2.2),
        ((0.25, 0.66, 0.55), -4.0), ((0.97, 0.42, 0.32), -5.4), ((1.0, 0.68, 0.42), -6.9),
    ]
    for n, (color, offset) in enumerate(lower):
        sheet(f"Lower{n}", wave(offset, 0.9 * n + 0.4), 0.14 * (n + 1), paper(f"Lower{n}", color), math.radians(34.0))
    # Answered, more quietly, from the top-right.
    upper = [((0.015, 0.20, 0.27), -5.3), ((0.02, 0.30, 0.34), -7.2), ((0.95, 0.44, 0.34), -9.0)]
    for n, (color, offset) in enumerate(upper):
        sheet(f"Upper{n}", wave(offset, 1.3 * n + 2.0, 0.8), 0.14 * (n + 1), paper(f"Upper{n}", color), math.radians(34.0 + 180.0))

    area_light((-7.0, 8.0, 9.0), (0.0, 0.0, 0.0), 2600.0, 3.2, (1.0, 0.95, 0.90))
    area_light((8.0, -6.0, 8.0), (0.0, 0.0, 0.0), 500.0, 14.0, (0.6, 0.85, 1.0))
    camera(scene, (0.0, 0.0, 20.0), (0.0, 0.0, 0.0), ortho=16.4)


# --- Under the sea ------------------------------------------------------------
# Six scenes from the world the app is named after. All but the tide pool
# are shot along +Y through open water. In the kelp forest and the coral
# garden the water is real (see `sea.water`): it has a surface, light
# fades and changes colour on its way down, and the sun shows as beams.
# The others stand in front of a painted wall of light.

def rays(rng, count, color, y=(14.0, 22.0), spread=11.0, alpha=(0.08, 0.20)):
    """Sunlight coming down through the water."""
    for _ in range(count):
        ray((rng.uniform(-spread, spread), rng.uniform(*y), 12.5), rng.uniform(-0.30, 0.08),
            rng.uniform(18.0, 27.0), rng.uniform(0.7, 2.3), color, rng.uniform(*alpha))


def forest(scene):
    """Inside a kelp forest. The stipes rise from the sea bed to the
    surface and turn to lie along it; every blade has a float at its
    root, so the blades reach upwards and stream with the current; and
    the sun comes down through the gaps in the canopy."""
    rng = random.Random(11)
    top = 11.0
    # Green coastal water, clear enough to see thirty metres through.
    water(scene, top, scatter=(0.007, 0.019, 0.022), absorb=(0.065, 0.018, 0.020), forward=0.55, bounces=1)
    # Daylight comes in through the surface overhead and from nowhere else.
    sky_light(scene, [(0.0, "#000c0a"), (0.47, "#03201a"), (0.53, "#9fd8c4"), (1.0, "#f0fff0")], 0.55)
    sunbeams((-4.0, 13.0, 16.0), 85.0, "#fff3d6", top, dim=0.3)

    # Giant kelp is olive and gold, and light comes through it.
    leaf = kelp_material("Leaf", "#3d3f10", "#77701c", "#bfa63a", 0.5, "#f0d060", 0.3, shine=0.4)
    stem = material("Stem", "#4f4a18", roughness=0.5, coat_weight=0.2)
    bulb = material("Float", "#a8982e", roughness=0.3, coat_weight=0.5, subsurface_weight=0.4, subsurface_radius=(0.4, 0.6, 0.1), subsurface_scale=0.03)
    # A handful of blades, no two alike: some arch up a little, some sag.
    blades = [kelp_blade(f"Leaf{i}", (leaf,), droop=rng.uniform(-0.14, 0.12), ruffle=rng.uniform(0.025, 0.045),
                         width=rng.uniform(0.10, 0.135), seed=rng.uniform(0.0, TAU), wave=rng.uniform(0.03, 0.07)) for i in range(6)]
    buoy = kelp_float("Float", bulb)
    up = Vector((0.0, 0.0, 1.0))

    # The current: everything leans with it, more the higher it grows.
    def current(z):
        return 0.45 * math.sin(0.33 * z + 1.1)

    def stipe(x0, y0, size, sway, heading):
        z0 = -9.5
        rise = top - 2.4 - z0
        k, phase, phase2 = rng.uniform(0.45, 0.75), rng.uniform(0.0, TAU), rng.uniform(0.0, TAU)
        path, step = [], 0.15
        for i in range(int(rise / step) + 1):
            s = i * step
            path.append(Vector((x0 + sway * math.sin(k * s + phase) + current(z0 + s) * s / rise, y0 + 0.4 * sway * math.sin(0.6 * k * s + phase2), z0 + s)))
        # Under the surface it turns over and lies along the current.
        along = Vector((math.cos(heading), math.sin(heading), 0.0))
        canopy = len(path)
        for i in range(int(rng.uniform(3.0, 6.5) / step)):
            turned = min(1.0, i * step / 2.6) * math.pi / 2.0
            lift = math.cos(turned) if path[-1].z < top - 0.45 else 0.0
            path.append(path[-1] + (up * lift + along * max(0.25, math.sin(turned))).normalized() * step)
        tubes("Stipe", [path[::2]], 0.045 * size, stem, sides=3)
        i, side = int(rng.uniform(0.0, 0.5) / step), rng.choice((-1.0, 1.0))
        while i < len(path) - 2:
            p = path[i]
            # Out to one side and upwards, held there by its float; flatter
            # once the stipe is lying at the surface.
            turn_about = rng.uniform(-1.1, 1.1)
            out = Vector((side * math.cos(turn_about) + 0.55 + 0.5 * current(p.z), math.sin(turn_about), 0.0)).normalized()
            lift = math.radians(rng.uniform(12.0, 76.0) if i < canopy else rng.uniform(-6.0, 22.0))
            direction = (out * math.cos(lift) + up * math.sin(lift)).normalized()
            # Broad side roughly to the camera, turned a good way about its
            # own length, so some show their face and some their edge.
            turn = facing(direction, up=(0.0, -1.0, 0.25)) @ Quaternion((1.0, 0.0, 0.0), rng.uniform(-0.7, 0.7))
            length = size * rng.uniform(0.75, 1.8)
            float_size = 0.24 * size
            instance(buoy, p, turn, float_size)
            instance(rng.choice(blades), p + direction * (float_size * 0.9), turn, length)
            i += max(1, int(size * rng.uniform(0.18, 0.75) / step))
            side = -side if rng.random() < 0.8 else side

    def plant(x, y, size, sway):
        """Two or three stipes from one holdfast, wound loosely together."""
        heading = rng.uniform(-0.5, 0.5) + (0.0 if rng.random() < 0.7 else math.pi)
        for _ in range(rng.randint(2, 3)):
            stipe(x + rng.uniform(-0.35, 0.35), y + rng.uniform(-0.35, 0.35), size * rng.uniform(0.85, 1.1), sway, heading + rng.uniform(-0.4, 0.4))

    for x, y, size in [(-11.5, 15, 1.0), (-8.2, 12, 1.1), (-4.6, 16, 0.9), (-1.2, 14, 0.85),
                       (2.8, 17, 0.9), (5.9, 12, 1.1), (9.0, 15, 1.0), (12.0, 13, 1.05)]:
        plant(x, y, size, 0.5)
    for x, y, size in [(-7.6, 2.5, 1.2), (-5.6, 0.0, 1.3), (-3.9, 3.5, 1.05), (4.3, 3.0, 1.1), (5.9, -0.5, 1.35), (7.9, 2.0, 1.15)]:
        plant(x, y, size, 0.42)
    for x, y, size in [(-5.2, -8.0, 1.4), (-4.1, -10.5, 1.25), (4.5, -8.5, 1.4), (5.4, -6.5, 1.15)]:
        plant(x, y, size, 0.3)

    # The canopy: blades lying flat under the surface, thick over the
    # plants and thin over the open water between them. It is what makes
    # a kelp forest dim, and its gaps are what let the beams through.
    for _ in range(820):
        x, y = rng.uniform(-19.0, 19.0), rng.uniform(-15.0, 36.0)
        if rng.random() > (0.14 if abs(x) < 3.2 and y > -5.0 else 0.9):
            continue
        heading = rng.uniform(-0.7, 0.7) + (0.0 if rng.random() < 0.7 else math.pi)
        direction = Vector((math.cos(heading), math.sin(heading), rng.uniform(-0.12, 0.12))).normalized()
        instance(rng.choice(blades), (x, y, top - rng.uniform(0.25, 1.3)), facing(direction, up=(0.0, 0.0, 1.0)) @ Quaternion((1.0, 0.0, 0.0), rng.uniform(-0.4, 0.4)),
                 rng.uniform(2.2, 3.8))

    # Fish among the stipes: a small school a long way off, and a few
    # bright ones nearer, the colour of the garibaldi that live in kelp.
    shy = fish_school("Shy", fish_livery("Shy", "#2c4a3c", "#7f9a86", "#dfe9dc", "#e9f0d0", "#6f8f7a", dapple=0.0))
    for _ in range(22):
        p = Vector((rng.uniform(0.5, 8.5), rng.uniform(10.0, 15.0), rng.uniform(1.6, 5.4)))
        instance(rng.choice(shy), p, facing((-1.0, rng.uniform(-0.2, 0.2), rng.uniform(-0.12, 0.12))), rng.uniform(0.4, 0.62))
    bright = fish_school("Bright", fish_livery("Bright", "#e8531a", "#ff8a24", "#ffd27a", "#ffb347", "#ff9a2e", shimmer="#ffe7a0", dapple=0.0), depth=1.2)
    for x, y, z, heading, size in [(-6.3, 0.2, 1.7, (1.0, -0.2, 0.12), 0.8), (-6.9, 2.6, -2.4, (1.0, 0.1, 0.05), 0.55),
                                   (6.7, -0.2, -1.5, (-1.0, -0.15, 0.1), 0.9), (5.3, 1.5, -2.7, (-1.0, 0.1, -0.05), 0.6)]:
        instance(rng.choice(bright), (x, y, z), facing(heading), size)

    # Motes adrift in the water: they flare where a shaft of sun finds them.
    mote = ball_data("Mote", 2, material("Mote", "#f4fff4", roughness=0.6, emission_color="#dff5e6", emission_strength=0.08))
    for _ in range(260):
        instance(mote, (rng.uniform(-9.0, 9.0), rng.uniform(-13.0, 12.0), rng.uniform(-5.5, 6.0)), scale=rng.uniform(0.012, 0.04)).visible_shadow = False

    # Focused on the plants in the middle distance, where the detail is,
    # and looking a little way up towards the light.
    camera(scene, (0.0, -20.0, -0.4), (0.0, 0.0, 0.8), lens=50.0, fstop=0.45, focus=21.5)


def shoal(scene):
    """A school of fish circling the picture, and one going the other way."""
    rng = random.Random(5)
    water = "#1479b8"
    world(scene, srgb("#1c6fb0"), 0.7)
    backdrop([(0.0, "#04203f"), (0.4, "#0a5697"), (0.75, "#2a9fd6"), (1.0, "#b4eefc")], y=26.0, lo=-10.5, hi=10.5)
    sprite((1.5, 25.0, 9.0), 12.0, "#effcff", 1.0, 0.7, 1.5)
    rays(rng, 9, "#d6f6ff")

    school = fish_school("Fish", fish_livery("Fish", "#0d3f8f", "#2f9fe2", "#f4fbff", "#ffd640", "#ffc533", water=water, haze=(17.0, 46.0, 0.85)))
    rebel = fish_mesh("Rebel", fish_livery("Rebel", "#d43f1a", "#ff7a2a", "#fff0cf", "#fff8ea", "#ffa838", shimmer="#ffe08a",
                                           water=water, haze=(17.0, 60.0, 0.85)), bend=-0.5, depth=1.08)
    theta = -0.82
    stranger = Vector((6.5 * math.cos(theta), -3.4, 3.8 * math.sin(theta)))
    placed = []

    def ring(count, a, b, depth, sizes, loose):
        for i in range(count):
            angle = TAU * (i + rng.uniform(-0.4, 0.4)) / count
            k = 1.0 + rng.uniform(-loose, loose)
            p = Vector((a * k * math.cos(angle), rng.uniform(*depth), b * k * math.sin(angle)))
            size = rng.uniform(*sizes)
            # Nobody swims through anybody, and the school opens up around
            # the one coming the other way.
            if any((p - q).length < 0.42 * (size + other) for q, other in placed):
                continue
            if math.hypot(p.x - stranger.x, p.z - stranger.z) < 1.35 and abs(p.y - stranger.y) < 5.0:
                continue
            placed.append((p, size))
            heading = Vector((-a * math.sin(angle), rng.uniform(-0.2, 0.2) * a, b * math.cos(angle)))
            # Backs up where they swim level, and outwards on the way up
            # and down, so there is always a flank to look at.
            up = Vector((0.5 * math.cos(angle), 0.0, 1.0 + 0.5 * math.sin(angle)))
            turn = facing(heading, up) @ Quaternion((1.0, 0.0, 0.0), rng.uniform(-0.22, 0.22))
            # A wave of tail beats runs round the ring.
            stroke = math.sin(angle * 9.0 + rng.uniform(-0.9, 0.9))
            instance(school[min(4, int((stroke * 0.5 + 0.5) * 5.0))], p, turn, size)

    ring(190, 6.7, 3.95, (-2.5, 3.0), (0.62, 1.15), 0.13)
    # The same ring again, deeper in: it reads as the far side of the school.
    ring(170, 10.4, 6.1, (7.0, 13.0), (0.7, 1.2), 0.11)
    # A few so close that the lens cannot hold them.
    for x, y, z, angle, size in [(-3.1, -10.2, 1.75, 2.6, 0.85), (2.9, -9.4, 1.95, 0.9, 0.7), (-2.6, -10.8, -1.9, 3.9, 0.8)]:
        heading = Vector((-math.sin(angle), 0.1, math.cos(angle) * 0.6))
        instance(school[2], (x, y, z), facing(heading, Vector((0.5 * math.cos(angle), 0.0, 1.0 + 0.5 * math.sin(angle)))), size)
    instance(rebel, stranger, facing((6.7 * math.sin(theta), 0.12, -3.95 * math.cos(theta))), 1.6)

    specks(120, ((-9.0, 9.0), (-12.0, 12.0), (-5.5, 5.5)), (0.015, 0.045), "#eafcff", 1.5, seed=9)
    sun((1.0, -6.0, 12.0), 3.0, "#f2fbff")
    # From behind and above as well: it comes through the fins.
    sun((-3.0, 9.0, 12.0), 1.6, "#dff6ff")
    area_light((0.0, -12.0, -6.0), (0.0, 0.0, 0.0), 600.0, 14.0, "#7fd0ff")
    camera(scene, (0.0, -20.0, 0.0), (0.0, 0.0, 0.0), lens=50.0, fstop=0.35, focus=20.0)


def jellies(scene):
    """Jellyfish drifting in deep water, lit from inside."""
    rng = random.Random(21)
    backdrop([(0.0, "#05021a"), (0.45, "#120c4a"), (1.0, "#2c2188")], y=26.0, lo=-10.5, hi=10.5, lights_scene=False)
    # Two clouds of colour in the water behind them. (At different depths:
    # see-through sheets in the same plane fight.)
    sprite((-7.5, 24.4, -5.0), 13.0, "#7a2bbd", 1.0, 0.5, 1.4)
    sprite((8.0, 25.3, 5.5), 12.0, "#2b6bd6", 1.0, 0.45, 1.4)

    #    x     y     z    size  colour     pale       tilt  pitch  open  reach
    for x, y, z, size, color, pale, tilt, pitch, openness, reach in [
        (-5.5, 0.5, 2.5, 1.70, "#4fe6ff", "#d9fbff", 0.30, 0.22, 0.75, 3.6),
        (5.8, -0.5, -0.6, 1.50, "#ff62d0", "#ffd9f3", -0.36, -0.20, 0.45, 3.4),
        (4.9, 3.0, 3.5, 0.95, "#ffae6e", "#fff0dd", -0.20, 0.30, 0.85, 3.8),
        (-6.0, 2.0, -2.2, 1.05, "#a987ff", "#ece2ff", 0.40, -0.25, 0.35, 3.6),
        (-2.5, 7.0, 4.0, 0.62, "#74f2cb", "#e2fff5", 0.15, 0.2, 0.6, 4.0),
        (2.3, 8.0, -3.0, 0.58, "#ff8ab4", "#ffe3ee", -0.25, -0.15, 0.8, 4.0),
        (0.5, 10.0, 4.6, 0.46, "#93c9ff", "#e6f3ff", 0.05, 0.25, 0.5, 4.0),
        (-1.0, 9.0, -3.6, 0.50, "#c39cff", "#f1e6ff", 0.30, -0.2, 0.7, 4.0),
        # One close to the lens, out of focus, for depth.
        (-1.3, -10.5, -2.3, 0.62, "#7d6bff", "#e4e0ff", -0.3, 0.3, 0.6, 3.0),
    ]:
        jellyfish((x, y, z), size, color, pale, tilt, turn=rng.uniform(0.0, TAU), pitch=pitch, openness=openness,
                  seed=rng.randrange(10 ** 6), reach=reach, spots=7.0 if color in ("#ffae6e", "#a987ff", "#ff8ab4") else 0.0)
        # The water around each one catches some of its light.
        sprite((x, y + 0.6 + 0.01 * size, z), 3.2 * size, color, 1.0, 0.16, 1.9)

    # A little light from far above.
    rays(rng, 5, "#6b74ff", alpha=(0.025, 0.06))
    # What drifts in deep water: small near the lens turns into soft discs.
    specks(170, ((-9.0, 9.0), (-12.0, 14.0), (-5.5, 5.5)), (0.012, 0.04), "#bfe6ff", 1.3, seed=14)
    specks(26, ((-6.5, 6.5), (-16.5, -13.0), (-4.0, 4.0)), (0.02, 0.04), "#8f9dff", 0.5, seed=4)
    camera(scene, (0.0, -20.0, 0.0), (0.0, 0.0, 0.0), lens=50.0, fstop=0.35, focus=20.0)


def bubbles(scene):
    """Soap bubbles everywhere, drifting up through a pastel sky."""
    rng = random.Random(33)
    world(scene, srgb("#fff0f6"), 0.9)
    backdrop([(0.0, "#ffc4dc"), (0.5, "#e0c4ff"), (1.0, "#b6e0ff")], y=26.0, lo=-10.5, hi=10.5)
    # Soft clouds of colour in the sky behind. (Each at its own depth.)
    for i, (x, z, radius, color) in enumerate([(-7.0, -4.0, 9.0, "#ffd9a8"), (8.0, 4.5, 10.0, "#c8f0ff"), (-5.0, 6.0, 7.0, "#f5d0ff"), (6.0, -6.0, 8.0, "#ffc0d8")]):
        sprite((x, 24.0 + 0.4 * i, z), radius, color, 1.0, 0.5, 1.5)

    def soap(seed):
        """A soap film: clear where you look straight through it, a mirror
        towards its rim, and all of it tinted by the colours a film that
        thin gives to light. The film drains downwards and swirls as it
        goes, so the colours run in bands across the bubble."""
        m = glow("Soap", "#ffffff", 1.0)
        tree = m.node_tree
        emission = next(n for n in tree.nodes if n.type == "EMISSION")
        weight = tree.nodes.new("ShaderNodeLayerWeight")
        weight.inputs["Blend"].default_value = 0.32
        facing = weight.outputs["Facing"]
        coords = tree.nodes.new("ShaderNodeTexCoord")
        swirl = tree.nodes.new("ShaderNodeTexNoise")
        swirl.inputs["Scale"].default_value = 1.1
        swirl.inputs["Detail"].default_value = 3.0
        swirl.inputs["Distortion"].default_value = 1.8
        tree.links.new(coords.outputs["Object"], swirl.inputs["Vector"])
        being = tree.nodes.new("ShaderNodeObjectInfo")
        thickness = math_node(tree, "ADD", math_node(tree, "MULTIPLY", coordinate(tree, "Z"), 0.9),
                              math_node(tree, "ADD", math_node(tree, "MULTIPLY", swirl.outputs[0], 1.6),
                                        math_node(tree, "ADD", math_node(tree, "MULTIPLY", being.outputs["Random"], 3.0), seed)))
        hue = color_ramp(tree, [(0.0, "#ff6fd8"), (0.17, "#7f8cff"), (0.34, "#5fdcff"), (0.5, "#7dffb0"),
                                (0.67, "#ffee6a"), (0.84, "#ff9a6f"), (1.0, "#ff6fd8")], "LINEAR")
        tree.links.new(math_node(tree, "FRACT", thickness), hue.inputs[0])
        tree.links.new(hue.outputs["Color"], emission.inputs["Color"])
        tree.links.new(remap(tree, math_node(tree, "POWER", facing, 2.0), 0.0, 1.0, 0.3, 1.05), emission.inputs["Strength"])
        see_through(tree, emission.outputs[0], remap(tree, math_node(tree, "POWER", facing, 1.8), 0.0, 1.0, 0.05, 0.85))
        out, film = surface_of(m)
        mirror = tree.nodes.new("ShaderNodeBsdfGlossy")
        mirror.inputs["Roughness"].default_value = 0.02
        tree.links.new(mix_color(tree, 0.45, "#ffffff", hue.outputs["Color"]), mirror.inputs["Color"])
        both = tree.nodes.new("ShaderNodeMixShader")
        tree.links.new(remap(tree, math_node(tree, "POWER", facing, 2.4), 0.0, 1.0, 0.07, 0.6), both.inputs[0])
        tree.links.new(film, both.inputs[1])
        tree.links.new(mirror.outputs[0], both.inputs[2])
        tree.links.new(both.outputs[0], out.inputs["Surface"])
        return m

    films = [ball_data("Bubble", 5, soap(seed)) for seed in (0.0, 0.37, 0.71)]

    # Big ones first, then smaller and smaller into the gaps, over the
    # whole picture; two bubbles may lean on each other but not swallow
    # each other.
    placed = []

    def room(x, z, r, lap):
        return all(math.hypot(x - px, z - pz) > (r + pr) * lap for px, _, pz, pr in placed)

    for x, y, z, r in [(-6.1, 0.0, 2.7, 1.75), (6.3, -1.0, -2.5, 1.95), (-5.4, 1.0, -3.3, 1.25), (5.3, 2.0, 3.2, 1.35),
                       (-0.9, 3.0, 3.6, 1.0), (1.4, 2.0, -3.8, 1.1), (-2.2, -1.0, -0.4, 1.3), (2.6, 1.0, 0.7, 0.95)]:
        placed.append((x, y, z, r))
    for lo, hi, count, lap in [(0.5, 0.9, 16, 0.86), (0.2, 0.45, 40, 0.9), (0.07, 0.16, 70, 1.0)]:
        made = tries = 0
        while made < count and tries < 4000:
            tries += 1
            x, z, r = rng.uniform(-8.6, 8.6), rng.uniform(-5.4, 5.4), rng.uniform(lo, hi)
            if room(x, z, r, lap):
                placed.append((x, rng.uniform(-5.0, 7.0), z, r))
                made += 1
    for x, y, z, r in placed:
        bubble = instance(rng.choice(films), (x, y, z), (rng.uniform(-0.4, 0.4), rng.uniform(-0.4, 0.4), rng.uniform(0.0, TAU)), r)
        bubble.visible_shadow = False
    # Far ones, so far out of focus that they are only discs of light.
    for _ in range(22):
        bubble = instance(rng.choice(films), (rng.uniform(-16.0, 16.0), rng.uniform(14.0, 22.0), rng.uniform(-10.0, 10.0)), scale=rng.uniform(0.5, 1.4))
        bubble.visible_shadow = False

    # A few glints, where a bubble catches the sun.
    spark = glow("Glint", "#ffffff", 2.2)
    star = [(0.0, 0.0, 1.0), (0.1, 0.0, 0.1), (1.0, 0.0, 0.0), (0.1, 0.0, -0.1),
            (0.0, 0.0, -1.0), (-0.1, 0.0, -0.1), (-1.0, 0.0, 0.0), (-0.1, 0.0, 0.1)]
    glint = mesh_data("Glint", star, [tuple(range(8))], (spark,), smooth=False)
    for x, z, r in [(-5.2, 3.7, 0.3), (7.2, -1.4, 0.28), (-6.2, -2.6, 0.2), (4.5, 4.0, 0.2), (-1.5, 0.4, 0.2), (2.0, -3.2, 0.16)]:
        instance(glint, (x, -6.0, z), scale=r).visible_shadow = False

    # A window behind the camera: four bright panes. Nothing shows a soap
    # bubble like the window curved across it, and again, upside down, on
    # its far wall.
    panes = []
    for i, j in ((0, 0), (1, 0), (0, 1), (1, 1)):
        x0, z0 = -2.6 + i * 2.8, -2.6 + j * 2.8
        panes.append(mesh_object("Pane", [(x0, 0, z0), (x0 + 2.4, 0, z0), (x0 + 2.4, 0, z0 + 2.4), (x0, 0, z0 + 2.4)], [(0, 1, 2, 3)],
                                 glow("Pane", "#ffffff", 16.0), smooth=False))
    frame = empty((-13.0, -22.0, 12.0), name="Window")
    aim(frame, (0.0, 0.0, 0.0))
    frame.rotation_euler.rotate_axis("X", math.radians(90.0))
    for pane in panes:
        pane.parent = frame
        pane.visible_diffuse = pane.visible_shadow = False
    area_light((8.0, -12.0, -6.0), (0.0, 0.0, 0.0), 500.0, 3.0, "#ffe6f4", round=True)
    camera(scene, (0.0, -20.0, 0.0), (0.0, 0.0, 0.0), lens=50.0, fstop=0.3, focus=20.0)


def edgewise(rng, half=(8.6, 5.5), inner=0.5):
    """A random place in the picture, far more often near its edge than in
    its middle, which the recording covers anyway."""
    while True:
        x, y = rng.uniform(-half[0], half[0]), rng.uniform(-half[1], half[1])
        edge = max(abs(x) / half[0], abs(y) / half[1])
        if rng.random() < 0.08 + 0.92 * max(0.0, (edge - inner) / (1.0 - inner)) ** 1.2:
            return x, y


def tidepool(scene):
    """A tide pool from above: pebbles, sea glass, shells, sea stars,
    urchins and anemones under rippling water and the bright net sunlight
    draws through it."""
    rng = random.Random(8)
    world(scene, srgb("#bfeff0"), 0.5)

    def wet(m, strength=0.36):
        caustics(m, "#f2ffff", strength, 0.8, wander=1.6)
        return m

    # --- Sand: rippled by the last tide, mottled, with dark grains and
    # white crumbs of shell in it.
    sand = material("Sand", "#d9bb8c", roughness=0.5, coat_weight=0.2, coat_roughness=0.3)
    tree = sand.node_tree
    coords = tree.nodes.new("ShaderNodeTexCoord")

    def texture(kind, scale, detail=2.0):
        node = tree.nodes.new(kind)
        node.inputs["Scale"].default_value = scale
        if "Detail" in node.inputs:
            node.inputs["Detail"].default_value = detail
        tree.links.new(coords.outputs["Object"], node.inputs["Vector"])
        return node

    patches, grains, crumbs = texture("ShaderNodeTexNoise", 0.55, 3.0), texture("ShaderNodeTexNoise", 260.0), texture("ShaderNodeTexVoronoi", 70.0)
    tone = tree.nodes.new("ShaderNodeHueSaturation")
    tone.inputs["Color"].default_value = (*srgb("#d9bb8c"), 1.0)
    tree.links.new(math_node(tree, "MULTIPLY", remap(tree, patches.outputs[0], 0.3, 0.7, 0.86, 1.08), remap(tree, grains.outputs[0], 0.3, 0.7, 0.86, 1.12)),
                   tone.inputs["Value"])
    being = tree.nodes.new("ShaderNodeTexWhiteNoise")
    tree.links.new(crumbs.outputs["Position"], being.inputs["Vector"])
    speck = remap(tree, crumbs.outputs["Distance"], 0.0, 0.10, 1.0, 0.0)
    dark = math_node(tree, "MULTIPLY", speck, remap(tree, being.outputs["Value"], 0.55, 0.6, 0.0, 0.7))
    light = math_node(tree, "MULTIPLY", speck, remap(tree, being.outputs["Value"], 0.25, 0.2, 0.0, 0.8))
    tree.links.new(mix_color(tree, light, mix_color(tree, dark, tone.outputs["Color"], "#5d4a37"), "#fff8ec"), sand.node_tree.nodes["Principled BSDF"].inputs["Base Color"])
    bump(sand, "noise", scale=150.0, strength=0.35, distance=0.01, detail=4.0)
    wet(sand)

    def bed(x, y):
        ripple = 0.045 * math.sin(2.7 * (0.86 * x + 0.5 * y) + 1.2 * math.sin(0.7 * (0.86 * y - 0.5 * x)))
        return ripple + 0.06 * math.sin(0.45 * x + 0.3) * math.cos(0.5 * y) + 0.02 * math.sin(3.4 * y + 0.6 * x)

    surface("Sand", 11.0, 260, bed, sand)

    # --- Pebbles: sea-worn, speckled, each a little off round.
    def stone(color):
        m = material("Stone", color, roughness=0.42, coat_weight=0.3, coat_roughness=0.22)
        t = m.node_tree
        place = t.nodes.new("ShaderNodeTexCoord")
        flecks = t.nodes.new("ShaderNodeTexVoronoi")
        flecks.inputs["Scale"].default_value = 9.0
        t.links.new(place.outputs["Object"], flecks.inputs["Vector"])
        veins = t.nodes.new("ShaderNodeTexNoise")
        veins.inputs["Scale"].default_value = 2.2
        veins.inputs["Detail"].default_value = 5.0
        t.links.new(place.outputs["Object"], veins.inputs["Vector"])
        one = t.nodes.new("ShaderNodeObjectInfo")
        shade = t.nodes.new("ShaderNodeHueSaturation")
        shade.inputs["Color"].default_value = (*srgb(color), 1.0)
        t.links.new(math_node(t, "MULTIPLY", remap(t, one.outputs["Random"], 0.0, 1.0, 0.78, 1.15),
                              math_node(t, "MULTIPLY", remap(t, flecks.outputs["Distance"], 0.0, 0.5, 0.78, 1.08), remap(t, veins.outputs[0], 0.35, 0.65, 0.85, 1.12))),
                    shade.inputs["Value"])
        t.links.new(shade.outputs["Color"], m.node_tree.nodes["Principled BSDF"].inputs["Base Color"])
        return wet(m)

    stones = []
    for index, color in enumerate(("#f1ede4", "#b9b4aa", "#6f6a66", "#d8c3a5", "#8e9aa0", "#e4b7a0", "#4b5258")):
        data = ball_data("Stone", 4, stone(color))
        for v in data.vertices:
            v.co *= 1.0 + 0.14 * noise.noise(v.co * 0.9 + Vector((index * 3.1, 0.0, 0.0)))
        stones.append(data)
    for _ in range(64):
        x, y = edgewise(rng)
        rx, ry, rz = rng.uniform(0.22, 0.8), rng.uniform(0.2, 0.6), rng.uniform(0.12, 0.3)
        instance(rng.choice(stones), (x, y, bed(x, y) + rz * 0.55), (0.0, 0.0, rng.uniform(0.0, TAU)), (rx, ry, rz))
    for _ in range(130):
        # Small ones everywhere, thinning out towards the middle.
        x, y = edgewise(rng, inner=0.15) if rng.random() < 0.8 else (rng.uniform(-8.5, 8.5), rng.uniform(-5.4, 5.4))
        r = rng.uniform(0.05, 0.15)
        instance(rng.choice(stones), (x, y, bed(x, y) + r * 0.3), (0.0, 0.0, rng.uniform(0.0, TAU)), (r, r * rng.uniform(0.7, 1.0), r * 0.6))

    # --- Sea glass: broken bottle, worn smooth and frosted by years of sand.
    glass = [material("SeaGlass", c, roughness=0.4, transmission_weight=1.0, ior=1.5, coat_weight=0.3, coat_roughness=0.1) for c in
             ("#8fe8cb", "#56c8dd", "#2f73e0", "#f2a84f", "#f0f8f3", "#7fd270")]
    for _ in range(20):
        x, y = edgewise(rng, inner=0.42)
        corners, start = rng.choice((3, 4, 4, 5)), rng.uniform(0.0, TAU)
        outline = []
        for k in range(corners):
            a = start + TAU * (k + rng.uniform(-0.18, 0.18)) / corners
            r = rng.uniform(0.34, 0.66)
            outline.append((r * math.cos(a), r * math.sin(a)))
        shard = outline_prism("SeaGlass", outline, rng.uniform(0.12, 0.2), (rng.choice(glass),), bevel=0.07, smooth=True)
        shard.location = (x, y, bed(x, y) + 0.03)
        shard.rotation_euler = (rng.uniform(-0.1, 0.1), rng.uniform(-0.1, 0.1), 0.0)
        soften = shard.modifiers.new("Subdivision", "SUBSURF")
        soften.levels = soften.render_levels = 2
        # Its shadow would be black (no caustics here); let the light through.
        shard.visible_shadow = False

    # --- Sea stars.
    for x, y, size, turn, color, pale, shadow, seed in [
        (-5.4, -2.8, 1.35, 0.4, "#ff7442", "#ffe6c4", "#c9431f", 3), (6.5, 3.5, 1.0, 1.3, "#8f63d6", "#eadcff", "#5a3a9a", 7),
        (7.3, -4.3, 0.66, 0.2, "#f2637e", "#ffe1e6", "#b83b58", 12), (-1.6, 4.7, 0.42, 2.2, "#ffab3d", "#fff0cf", "#cc7a1e", 5),
    ]:
        star = instance(starfish("SeaStar", (wet(starfish_material("SeaStar", color, pale, shadow), 0.28),), seed=seed),
                        (x, y, bed(x, y) + 0.02), (0.0, 0.0, turn), size)

    # --- Shells: scallops, snails and long augers.
    def valve(x, y, size, turn, inner, rim, band):
        nacre = wet(shell_material("Scallop", inner, rim, band), 0.3)
        shell = instance(scallop("Scallop", (nacre,)), (x, y, bed(x, y) + 0.03), (rng.uniform(-0.08, 0.08), rng.uniform(-0.08, 0.08), turn), size)
        shell.modifiers.new("Solidify", "SOLIDIFY").thickness = 0.03

    valve(-7.0, 3.6, 1.2, 2.4, "#f28a9b", "#ffd3c4", "#e8607a")
    valve(4.4, -4.3, 0.95, -0.5, "#e9a36a", "#ffe2bd", "#d07a3c")
    valve(-3.4, 4.5, 0.72, 3.5, "#b9a2e8", "#eee3ff", "#8f74cf")
    valve(7.7, 0.3, 0.78, 1.2, "#f6b0c0", "#fff0ea", "#e98aa2")
    for x, y, size, turn, inner, rim, band, shape in [
        (-4.5, -4.5, 0.46, 0.7, "#fff3df", "#f1d7ab", "#b06a35", (3.4, 2.1, 0.62, 0.5)),
        (3.0, 4.5, 0.40, 2.9, "#fff0f0", "#f7c6c9", "#d9667b", (3.2, 2.3, 0.60, 0.35)),
        (-7.9, 0.9, 0.36, 4.4, "#f5fbff", "#cfe6ee", "#5f93b0", (3.6, 2.0, 0.64, 0.7)),
    ]:
        mat = wet(shell_material("Snail", inner, rim, band, bands=16.0), 0.3)
        instance(spiral_shell("Snail", (mat,), *shape), (x, y, bed(x, y) + 0.55 * size * shape[2]), (rng.uniform(-0.1, 0.1), rng.uniform(-0.1, 0.1), turn), size)
    for x, y, size, turn, inner, rim, band in [(4.7, 5.0, 0.30, 0.5, "#fff4e2", "#e8c79a", "#9a5a2e"), (-5.2, 1.9, 0.26, 2.0, "#fbf1e6", "#dcc0a8", "#7a5440")]:
        mat = wet(shell_material("Auger", inner, rim, band, bands=30.0), 0.3)
        # A tall spire, lying on its side.
        instance(spiral_shell("Auger", (mat,), 7.0, 1.36, 0.46, 4.2), (x, y, bed(x, y) + 0.42 * size),
                 (math.radians(90.0), 0.0, turn), size)

    # --- Sand dollars, with the flower every one of them carries.
    dollar = material("SandDollar", "#ece0cb", roughness=0.55)
    t = dollar.node_tree
    px, py = coordinate(t, "X"), coordinate(t, "Y")
    radius = math_node(t, "SQRT", math_node(t, "ADD", math_node(t, "MULTIPLY", px, px), math_node(t, "MULTIPLY", py, py)))
    petal = math_node(t, "POWER", remap(t, math_node(t, "COSINE", math_node(t, "MULTIPLY", math_node(t, "ARCTAN2", py, px), 5.0)), -1.0, 1.0), 1.5)
    edge = math_node(t, "ABSOLUTE", math_node(t, "SUBTRACT", radius, math_node(t, "ADD", math_node(t, "MULTIPLY", petal, 0.46), 0.14)))
    t.links.new(mix_color(t, remap(t, edge, 0.0, 0.04, 0.5, 0.0), "#ece0cb", "#a8906c"), dollar.node_tree.nodes["Principled BSDF"].inputs["Base Color"])
    bump(dollar, "noise", scale=60.0, strength=0.25, distance=0.01)
    wet(dollar, 0.3)
    for x, y, size, turn in [(1.9, -4.5, 0.62, 0.3), (-7.5, -1.3, 0.5, 1.1)]:
        disc = outline_prism("SandDollar", [(math.cos(TAU * k / 48), math.sin(TAU * k / 48)) for k in range(48)], 0.09, (dollar,), bevel=0.04, smooth=True)
        disc.location, disc.scale, disc.rotation_euler = (x, y, bed(x, y) + 0.01), (size, size, size), (0.05, -0.04, turn)

    # --- Urchins and anemones.
    for x, y, size, body, spine, seed in [(5.5, -1.7, 0.50, "#3d2466", "#8d5fd3", 2), (-2.3, -4.6, 0.36, "#4a1830", "#c2456e", 6)]:
        urchin((x, y, bed(x, y) + 0.05), size, wet(material("Urchin", body, roughness=0.5), 0.2),
               wet(material("UrchinSpine", spine, roughness=0.35, coat_weight=0.4), 0.2), seed=seed)
    for x, y, size, column, disc_color, arm, tip, seed in [(-7.25, -4.25, 0.74, "#2f8f5c", "#9df0bb", "#4fd896", "#f2fff0", 4),
                                                           (1.0, 4.3, 0.52, "#c94f7a", "#ffc9da", "#ff8fb4", "#fff3f6", 9)]:
        # Tentacles you can see a little light through, paler at the tip.
        arms = material("AnemoneArm", arm, roughness=0.4, subsurface_weight=0.5, subsurface_radius=(0.4, 0.4, 0.2), subsurface_scale=0.05, coat_weight=0.3)
        t = arms.node_tree
        shade = color_ramp(t, [(0.0, column), (0.35, arm), (0.85, arm), (1.0, tip)])
        t.links.new(sea_attribute(t, "along"), shade.inputs[0])
        t.links.new(shade.outputs["Color"], principled(arms).inputs["Base Color"])
        # The disc: fine lines out from the mouth, as the animal is built.
        face = material("AnemoneDisc", disc_color, roughness=0.45, coat_weight=0.3)
        t = face.node_tree
        px, py = coordinate(t, "X"), coordinate(t, "Y")
        lines = math_node(t, "ABSOLUTE", math_node(t, "SINE", math_node(t, "MULTIPLY", math_node(t, "ARCTAN2", py, px), 24.0)))
        t.links.new(mix_color(t, remap(t, lines, 0.0, 0.5, 0.35, 0.0), disc_color, column), principled(face).inputs["Base Color"])
        anemone((x, y, bed(x, y) - 0.05), size, wet(material("AnemoneColumn", column, roughness=0.5), 0.2), wet(face, 0.2), wet(arms, 0.2),
                material("AnemoneMouth", "#2a1418", roughness=0.4), seed=seed)

    # --- The water over it all. It bends what lies under it, and its
    # ripples catch the sky.
    water = material("Water", "#ffffff", roughness=0.0, transmission_weight=1.0, ior=1.33)
    t = water.node_tree
    place = t.nodes.new("ShaderNodeTexCoord")
    swell, ripple = t.nodes.new("ShaderNodeTexNoise"), t.nodes.new("ShaderNodeTexNoise")
    swell.inputs["Scale"].default_value, ripple.inputs["Scale"].default_value = 0.28, 1.5
    swell.inputs["Detail"].default_value, ripple.inputs["Detail"].default_value = 2.0, 3.0
    for node in (swell, ripple):
        t.links.new(place.outputs["Object"], node.inputs["Vector"])
    waves = t.nodes.new("ShaderNodeBump")
    waves.inputs["Strength"].default_value = 0.4
    waves.inputs["Distance"].default_value = 1.0
    t.links.new(math_node(t, "ADD", swell.outputs[0], math_node(t, "MULTIPLY", ripple.outputs[0], 0.22)), waves.inputs["Height"])
    t.links.new(waves.outputs["Normal"], water.node_tree.nodes["Principled BSDF"].inputs["Normal"])
    top = floor(water, size=44.0, z=1.3)
    # Sunlight goes straight through (the net of light is painted on below).
    top.visible_shadow = False
    # A small bright patch of sky for the ripples to catch: wherever the
    # water tilts just so, it shows as a glint. Seen in the water, never
    # directly.
    sky = floor(glow("Sky", "#f6fdff", 26.0), size=1.5, z=17.5)
    sky.location = (-3.4, 2.8, 17.5)
    sky.visible_camera = sky.visible_diffuse = sky.visible_shadow = False

    sun((-5.0, 4.0, 9.0), 3.0, "#fff3dc", angle=0.1)
    area_light((6.0, -5.0, 8.0), (0.0, 0.0, 0.0), 600.0, 12.0, "#bff3ff")
    camera(scene, (0.0, 0.0, 20.0), (0.0, 0.0, 0.0), ortho=16.4)


def coral(scene):
    """A coral garden in clear water: heads of old reef rock grown over
    with corals, sponges and sea fans, sand between them, and a cloud of
    small fish over each."""
    rng = random.Random(17)
    seabed, top = -4.6, 6.4
    # Blue water you can see a long way through. (It swallows less red
    # than the real sea, or nothing here would keep its colour.)
    water(scene, top, scatter=(0.003, 0.009, 0.013), absorb=(0.045, 0.016, 0.009), forward=0.55, bounces=1)
    sky_light(scene, [(0.0, "#00080c"), (0.47, "#02202a"), (0.53, "#a6d8e8"), (1.0, "#f2fbff")], 0.40)
    # The sun is high and a little behind us, so the side of the reef we
    # see is the lit one.
    sunbeams((-5.0, -4.0, 16.0), 36.0, "#fff6e0", top, cells=1.0, dim=0.25, patches=0.14, shade=0.45)

    # Sand, combed into ripples by the swell.
    sand = material("Sand", "#e6d9bc", roughness=0.85)
    tree = sand.node_tree
    coords = tree.nodes.new("ShaderNodeTexCoord")
    combed = tree.nodes.new("ShaderNodeTexWave")
    combed.inputs["Scale"].default_value = 1.1
    combed.inputs["Distortion"].default_value = 6.0
    combed.inputs["Detail"].default_value = 3.0
    grit = tree.nodes.new("ShaderNodeTexNoise")
    grit.inputs["Scale"].default_value = 55.0
    grit.inputs["Detail"].default_value = 4.0
    for node in (combed, grit):
        tree.links.new(coords.outputs["Object"], node.inputs["Vector"])
    relief = tree.nodes.new("ShaderNodeBump")
    relief.inputs["Strength"].default_value = 0.3
    relief.inputs["Distance"].default_value = 0.08
    tree.links.new(math_node(tree, "ADD", factor_output(combed), math_node(tree, "MULTIPLY", grit.outputs[0], 0.2)), relief.inputs["Height"])
    tree.links.new(relief.outputs["Normal"], principled(sand).inputs["Normal"])
    surface("Seabed", 42.0, 160, lambda x, y: seabed + 0.25 * math.sin(0.5 * x + 0.3 * y) + 0.15 * math.sin(0.9 * y - 0.4 * x), sand)

    # --- What grows here. A few of each, to be stood about on the rock.
    stag = [branching_coral(f"Staghorn{i}", (coral_skin(f"Staghorn{i}", base, tip),), seed=i + 1, stems=rng.randint(4, 6))
            for i, (base, tip) in enumerate([("#a98a5c", "#f1e4c2"), ("#8c7a5e", "#a9bdea"), ("#a8745c", "#f2cdbd")])]
    tables = [table_coral(f"Table{i}", (coral_skin(f"Table{i}", base, tip, polyps=95.0, tips="rim", lo=0.5, hi=1.0),), seed=i + 1)
              for i, (base, tip) in enumerate([("#7d6a48", "#dccfa8"), ("#6f7a4c", "#d2d9ab")])]
    brains = []
    for i, (ridge, groove) in enumerate([("#a39a66", "#5f6a3c"), ("#a88c62", "#6a5a3a"), ("#8f9a70", "#4a5a3c")]):
        dome = ball_data(f"Brain{i}", 4, brain_coral_material(f"Brain{i}", ridge, groove))
        for v in dome.vertices:
            v.co *= 1.0 + 0.07 * noise.noise(v.co * 1.4 + Vector((i * 2.3, 0.0, 0.0)))
        brains.append(dome)
    fans = [sea_fan(f"Fan{i}", (coral_skin(f"Fan{i}", base, tip, polyps=170.0, rough=0.85),), seed=i + 1)
            for i, (base, tip) in enumerate([("#5b2f7a", "#ab7dcb"), ("#8f3a24", "#dc8f62"), ("#93752a", "#e3cc68")])]
    hollow = material("SpongeInside", "#2a1c14", roughness=0.9)
    sponges = [tube_sponge(f"Sponge{i}", coral_skin(f"Sponge{i}", base, tip, polyps=34.0, tips="top", lo=0.2, hi=1.0, rough=0.88), hollow, seed=i, flare=flare)
               for i, (base, tip, flare) in enumerate([("#b9962c", "#ecd97c", 1.0), ("#77679a", "#bbabda", 1.1), ("#6a3f3a", "#a8706a", 1.35)])]
    whips = [sea_whips(f"Whips{i}", (coral_skin(f"Whips{i}", base, tip, polyps=120.0),), seed=i) for i, (base, tip) in enumerate([("#9a4a2c", "#dd966c"), ("#8f7a2a", "#e1cd6e")])]
    stone = rock_material("Rock")
    rocks = [reef_rock(f"Rock{i}", stone, seed=i) for i in range(4)]
    up = Vector((0.0, 0.0, 1.0))

    def head(x, y, size, seed, crowd=1.0):
        """A head of rock at (x, y), and everything living on it: tables
        and staghorn on top where the light is, brain corals, sponges and
        fans down its sides."""
        centre = (x, y, seabed + size[2] * 0.5)
        instance(rocks[seed], centre, (0.0, 0.0, 0.0), size)
        girth = (size[0] + size[1] + size[2]) / 6.0

        def stand(data, direction, scale, lean=0.5, turn=None, sink=0.06):
            d = Vector(direction).normalized()
            upward = (up * (1.0 - lean) + d * lean).normalized()
            spin = rng.uniform(0.0, TAU) if turn is None else turn
            ahead = Vector((math.cos(spin), math.sin(spin), 0.0))
            return instance(data, on_rock(centre, size, seed, d) - upward * (sink * scale), facing(ahead, up=upward), scale)

        def somewhere(low, high):
            """A direction out of the rock, between two angles from straight
            up, and more often than not on the side we can see."""
            t, a = rng.uniform(low, high), rng.uniform(0.0, TAU)
            if math.sin(a) > 0.3 and rng.random() < 0.7:
                a = -a
            return (math.cos(a) * math.sin(t), math.sin(a) * math.sin(t), math.cos(t))

        for _ in range(round(5 * crowd)):
            where, wide = somewhere(0.1, 0.9), girth * rng.uniform(0.6, 1.05)
            stand(rng.choice(tables), where, wide, lean=0.25, sink=-0.35)
            if rng.random() < 0.5:   # a second storey, smaller, a little to one side
                stand(rng.choice(tables), Vector(where) + Vector((rng.uniform(-0.2, 0.2), rng.uniform(-0.2, 0.2), 0.0)), wide * 0.62, lean=0.25, sink=-1.1)
        for _ in range(round(12 * crowd)):
            stand(rng.choice(stag), somewhere(0.0, 1.35), girth * rng.uniform(0.5, 0.95), lean=0.4)
        for _ in range(round(20 * crowd)):
            r = girth * rng.uniform(0.14, 0.42)
            stand(rng.choice(brains), somewhere(0.4, 1.75), r, lean=1.0, sink=0.55).scale = (r, r, r * 0.7)
        for _ in range(round(6 * crowd)):
            # Fans stand square to the current, which here runs towards us.
            stand(rng.choice(fans), somewhere(0.3, 1.45), girth * rng.uniform(0.75, 1.3), lean=0.3, turn=rng.uniform(-0.45, 0.45))
        for _ in range(round(5 * crowd)):
            where, kind, tall = Vector(somewhere(0.5, 1.55)), rng.choice(sponges), girth * rng.uniform(0.35, 0.7)
            for _ in range(rng.randint(2, 4)):
                stand(kind, where + Vector((rng.uniform(-0.12, 0.12), rng.uniform(-0.12, 0.12), rng.uniform(-0.1, 0.1))), tall * rng.uniform(0.6, 1.1), lean=0.45)
        for _ in range(round(5 * crowd)):
            stand(rng.choice(whips), somewhere(0.2, 1.4), girth * rng.uniform(0.8, 1.3), lean=0.3)
        return centre

    left = head(-6.7, 2.0, (3.4, 3.0, 2.9), 0)
    right = head(6.9, 1.5, (3.2, 3.0, 3.3), 1)
    head(-2.7, 9.5, (1.7, 1.6, 1.3), 2, 0.5)
    head(2.6, 12.5, (2.0, 1.8, 1.5), 3, 0.5)
    head(-10.5, 15.0, (3.2, 3.0, 2.8), 3, 0.7)
    head(11.0, 17.0, (3.4, 3.0, 3.2), 2, 0.7)
    # Close to the lens and out of focus, in the bottom corners.
    head(-5.9, -9.2, (2.1, 2.0, 2.3), 1, 0.6)
    head(6.1, -9.6, (2.1, 2.0, 2.1), 0, 0.6)
    # Broken rock on the sand round them.
    for _ in range(26):
        x = rng.choice((-1.0, 1.0)) * rng.uniform(2.2, 10.5)
        y, r = rng.uniform(-3.0, 12.0), rng.uniform(0.12, 0.42)
        instance(rng.choice(rocks), (x, y, seabed + 0.25 * math.sin(0.5 * x + 0.3 * y) + 0.15 * math.sin(0.9 * y - 0.4 * x) + r * 0.2),
                 (rng.uniform(0.0, 3.0), rng.uniform(0.0, 3.0), rng.uniform(0.0, TAU)), (r, r * rng.uniform(0.7, 1.0), r * 0.6))

    # An anemone where the rock meets the sand, the colour they are by
    # daylight: tan, with tentacles that pale to pink at the tip.
    arms = material("AnemoneArm", "#9a8a5a", roughness=0.45, subsurface_weight=0.4, subsurface_radius=(0.5, 0.3, 0.2), subsurface_scale=0.06, coat_weight=0.2)
    tree = arms.node_tree
    shade = color_ramp(tree, [(0.0, "#8a7a4e"), (0.6, "#b3a070"), (1.0, "#efc3cf")])
    tree.links.new(sea_attribute(tree, "along"), shade.inputs[0])
    tree.links.new(shade.outputs["Color"], principled(arms).inputs["Base Color"])
    for x, y, size, seed in [(-3.3, 0.6, 0.55, 3), (3.9, -0.4, 0.5, 8)]:
        anemone((x, y, seabed + 0.25 * math.sin(0.5 * x + 0.3 * y) + 0.15 * math.sin(0.9 * y - 0.4 * x) - 0.03), size, material("AnemoneColumn", "#8a6a4a", roughness=0.6),
                material("AnemoneDisc", "#b89a78", roughness=0.5), arms, material("AnemoneMouth", "#3a1420", roughness=0.4), seed=seed)

    # Fish, the size they are: a hand long, hanging over the coral in
    # clouds, heads into the current; and a school of fusiliers passing
    # through further out.
    anthias = fish_school("Anthias", fish_livery("Anthias", "#e8642a", "#ff8f3d", "#ffd0a0", "#ff7ab0", "#f0a03c", shimmer="#ffb6e6", dapple=0.0), depth=1.15)
    chromis = fish_school("Chromis", fish_livery("Chromis", "#3f9a9a", "#7fd0c8", "#e6fff6", "#bff0e0", "#8fd8d0", dapple=0.0), depth=1.2)
    fusilier = fish_school("Fusilier", fish_livery("Fusilier", "#2f5fc8", "#5f9ae8", "#e9f4ff", "#ffd640", "#ffcf4a", dapple=0.0))
    for school, centre, count in ((anthias, left, 38), (chromis, right, 34)):
        for _ in range(count):
            p = Vector(centre) + Vector((rng.gauss(0.5, 1.9), rng.gauss(-0.6, 1.4), 2.1 + abs(rng.gauss(0.0, 1.5))))
            instance(rng.choice(school), p, facing((rng.uniform(-0.25, 0.25), -1.0 + rng.uniform(0.0, 0.5), rng.uniform(-0.15, 0.15)) if rng.random() < 0.25
                                                else (rng.choice((-1.0, 1.0)) * 1.0, rng.uniform(-0.5, 0.2), rng.uniform(-0.15, 0.15))), rng.uniform(0.26, 0.44))
    for i in range(30):
        p = Vector((6.5 - 0.5 * i + rng.uniform(-0.4, 0.4), 9.0 + rng.uniform(-2.5, 2.5), 0.8 + 0.8 * math.sin(i * 0.3) + rng.uniform(-0.5, 0.5)))
        instance(rng.choice(fusilier), p, facing((-1.0, rng.uniform(-0.1, 0.1), 0.22 * math.cos(i * 0.3))), rng.uniform(0.4, 0.55))

    mote = ball_data("Mote", 2, material("Mote", "#f4fbff", roughness=0.6, emission_color="#e2f2f8", emission_strength=0.06))
    for _ in range(90):
        instance(mote, (rng.uniform(-9.0, 9.0), rng.uniform(-13.0, 12.0), rng.uniform(-4.3, 5.0)), scale=rng.uniform(0.008, 0.022)).visible_shadow = False

    camera(scene, (0.0, -20.0, -1.7), (0.0, 0.0, -0.9), lens=50.0, fstop=0.4, focus=21.0)


# --- Elsewhere --------------------------------------------------------------

def sprinkles(scene):
    """Sprinkles, sugar pearls, stars and hearts on pink icing."""
    rng = random.Random(42)
    world(scene, srgb("#ffe3ee"), 0.35)

    def icing_height(x, y):
        return 0.25 * math.sin(0.5 * x + 0.6 * math.sin(0.4 * y)) + 0.15 * math.sin(0.7 * y - 0.3 * x)

    # Glaze: it has set with a skin on it, glossy, and a grain of sugar.
    icing = material("Icing", "#ff86bb", roughness=0.4, subsurface_weight=0.7, subsurface_radius=(1.0, 0.35, 0.5),
                     subsurface_scale=0.4, coat_weight=0.45, coat_roughness=0.16)
    bump(icing, "noise", scale=220.0, strength=0.07, distance=0.004, detail=3.0)
    surface("Icing", 11.0, 220, icing_height, icing)

    def candy(name, color, **more):
        """Sugar shell: waxy more than glassy, and no two pieces dyed quite
        alike."""
        m = material(name, color, **{"roughness": 0.33, "coat_weight": 0.4, "coat_roughness": 0.14, **more})
        tree = m.node_tree
        being = tree.nodes.new("ShaderNodeObjectInfo")
        dye = tree.nodes.new("ShaderNodeHueSaturation")
        dye.inputs["Color"].default_value = (*srgb(color), 1.0)
        tree.links.new(remap(tree, being.outputs["Random"], 0.0, 1.0, 0.488, 0.512), dye.inputs["Hue"])
        tree.links.new(remap(tree, being.outputs["Random"], 0.0, 1.0, 0.9, 1.08), dye.inputs["Value"])
        tree.links.new(dye.outputs["Color"], principled(m).inputs["Base Color"])
        return m

    radius, length = 0.085, 0.62
    colors = ("#fffdf5", "#ffd84d", "#5cc8ff", "#6ee7b7", "#b9a4ff", "#ff9a3d", "#ff4d6d", "#5a2e1f")
    pills = []
    for c in colors:
        skin = candy("Sprinkle", c)
        # Extruded, cut and tumbled: some straight, some with a bow in them.
        for bow in (-0.9, -0.35, 0.0, 0.4, 0.9):
            pill = capsule("Sprinkle", radius * rng.uniform(0.9, 1.08), length * rng.uniform(0.8, 1.1), skin)
            for v in pill.vertices:
                v.co.x += bow * radius * (v.co.z / (length / 2.0)) ** 2
            pills.append(pill)
    taken = []

    def free_spot(clearance, inner):
        """A place near the edge that nothing else is lying on."""
        for _ in range(400):
            x, y = edgewise(rng, (9.2, 6.0), inner)
            if all((x - a) ** 2 + (y - b) ** 2 > (clearance + c) ** 2 for a, b, c in taken):
                taken.append((x, y, clearance))
                return x, y
        return None

    # The big pieces first, so the small ones fit around them.
    heart_mats = [candy("Heart", c) for c in ("#ff4d6d", "#ffffff", "#ff9ecb")]
    for _ in range(16):
        place = free_spot(0.34, 0.35)
        if place:
            piece = outline_prism("Heart", heart_outline(40, 0.56), 0.08, (rng.choice(heart_mats),), bevel=0.02)
            piece.location = (place[0], place[1], icing_height(*place) + 0.01)
            piece.rotation_euler = (rng.uniform(-0.12, 0.12), rng.uniform(-0.12, 0.12), rng.uniform(0.0, TAU))
    star_mats = [candy("Star", c) for c in ("#ffd84d", "#fffdf5", "#5cc8ff")]
    for _ in range(26):
        place = free_spot(0.26, 0.35)
        if place:
            piece = outline_prism("Star", star_outline(5, 0.26, 0.115), 0.07, (rng.choice(star_mats),), bevel=0.015)
            piece.location = (place[0], place[1], icing_height(*place) + 0.01)
            piece.rotation_euler = (rng.uniform(-0.12, 0.12), rng.uniform(-0.12, 0.12), rng.uniform(0.0, TAU))
    pearls = [ball_data("Pearl", 3, candy("Pearl", "#fff8f0", coat_weight=1.0)), ball_data("Gold", 3, candy("Gold", "#e9c46a", metallic=1.0))]
    for _ in range(54):
        place = free_spot(0.14, 0.3)
        if place:
            r = rng.uniform(0.10, 0.15)
            instance(rng.choice(pearls), (place[0], place[1], icing_height(*place) + r * 0.85), scale=r)
    for _ in range(500):
        place = free_spot(0.19, 0.2)
        if place:
            lie = (math.pi / 2.0 + rng.uniform(-0.2, 0.2), 0.0, rng.uniform(0.0, TAU))
            instance(rng.choice(pills), (place[0], place[1], icing_height(*place) + radius * 0.95), lie)
    # Hundreds-and-thousands over everything, the middle included.
    dots = [ball_data("Nonpareil", 2, candy("Nonpareil", c)) for c in ("#fffdf5", "#ffd84d", "#5cc8ff", "#6ee7b7", "#b9a4ff", "#ff4d6d")]
    for _ in range(620):
        x, y = rng.uniform(-9.0, 9.0), rng.uniform(-5.8, 5.8)
        r = rng.uniform(0.028, 0.05)
        if all((x - a) ** 2 + (y - b) ** 2 > (c * 0.8 + r) ** 2 for a, b, c in taken):
            instance(rng.choice(dots), (x, y, icing_height(x, y) + r * 0.8), scale=r)

    area_light((-9.0, 8.0, 12.0), (0.0, 0.0, 0.0), 3000.0, 12.0, "#fffaf2")
    area_light((8.0, -6.0, 7.0), (0.0, 0.0, 0.0), 600.0, 12.0, "#ffd2e6")
    camera(scene, (0.0, 0.0, 20.0), (0.0, 0.0, 0.0), ortho=16.4)


def clouds(scene):
    """Above the clouds at dusk. A sea of cloud runs to the horizon, with
    banks heaped up out of it on either side; the sun has just gone down
    off to the left and still lights them from there, low and warm, while
    the sky lights the rest. Over them the sky itself, a thin moon and the
    first stars. Nothing else."""
    # Clouds are fog, and what they look like is the light going round
    # inside them: a sunbeam bounces dozens of times before it comes out
    # again. Cut that short and they are lumps of plaster with dark
    # creases; let it run and they glow.
    scene.cycles.volume_bounces = 64
    scene.cycles.max_bounces = 64
    # Only the clouds are rendered; the sky is painted and put behind them
    # when the picture is finished. It still lights them from all round:
    # the glow of the horizon from below, the blue from overhead.
    scene.render.film_transparent = True
    sky_light(scene, [(0.0, "#ffb37a"), (0.45, "#ff9fb0"), (0.62, "#b7a6ff"), (1.0, "#6f8dff")], 0.45)
    detail = scene.render.resolution_x / 1920.0
    noise = cloud_noise(3)
    # Far cloud sinks into the colour of the air along the horizon. (Near
    # cloud is made of plain cloud: the haze would be nothing there
    # anyway, and where a bank stands in the sea, two hazy clouds in one
    # place came out as a white-hot spot.)
    cloudy, hazy = cloud_material("Cloud"), cloud_material("FarCloud", haze=srgb("#f3a48f"), veil=0.5, far=(34.0, 150.0))

    sea = {"top": -3.5, "floor": -9.0, "ceiling": -0.4, "sinks": (0.0, -14.0, 2.4)}
    # The banks standing up out of the sea: tall on either side of us,
    # lower behind them. Each brings the sea round its own foot with it.
    # (x, how far off, base, width, seed, how heaped up)
    banks = []
    for n, (x, y, z, width, seed, heap) in enumerate([(-11.5, 8.0, -7.0, 17.0, 1, 1.5), (12.5, 12.0, -7.0, 17.0, 2, 1.3),
                                                      (-24.0, 40.0, -6.5, 20.0, 5, 1.2), (27.0, 50.0, -6.5, 22.0, 7, 1.0), (22.0, 96.0, -5.5, 26.0, 9, 0.7),
                                                      (-44.0, 118.0, -5.5, 30.0, 11, 0.7)]):
        pixels = width / (0.72 * (y + 20.0)) * scene.render.resolution_x
        # (The far ones softer: at that distance you see a cloud's shape,
        # not its surface.)
        banks.append(cloud(noise, f"Bank{n}", (x, y, z), width, seed, cloudy if y < 30.0 else hazy, across=int(min(640.0, max(96.0, pixels / 1.6))), sea=sea,
                           holes=list(banks), heap=heap, soft=1.0 + y / 60.0))
    # The rest of the sea, in three sheets, coarser the further off they
    # are. (They overlap a little: a sheet thins out over its last voxel,
    # and where two only met there was a slit with the bright sky in it.
    # And the nearest runs right up to the camera, sinking as it comes.)
    for name, mat, across, voxel in (("Near", cloudy, ((-17.0, 17.0), (-19.0, 22.5)), 0.045), ("Middle", hazy, ((-36.0, 36.0), (21.8, 63.0)), 0.08),
                                     ("Far", hazy, ((-84.0, 84.0), (61.5, 150.0)), 0.18)):
        cloud_bank(noise, name, mat, across, voxel / detail, holes=banks, **sea)

    # The last of the sun: low, from the left and a little this side of
    # the clouds, so that every heap has a warm side and a side in the
    # sky's own light, and the faces we see are not all in shade.
    sun((-9.0, -5.0, 2.4), 5.5, "#ff9552", angle=0.1)
    eye, target, lens = Vector((0.0, -20.0, 0.0)), Vector((0.0, 0.0, 1.4)), 50.0
    camera(scene, eye, target, lens=lens)
    # (Where the horizon comes in the picture, for the painted sky, whose
    # high cloud is seen through the same lens.)
    horizon = 0.5 - (target.z - eye.z) / (target - eye).length / (2.0 * 11.25 / lens)
    return {"behind": dusk_sky(scene.render.resolution_x, scene.render.resolution_y, horizon, lens=lens)}


def planets(scene):
    """Worlds in front of the Milky Way: a ringed giant low on the left and
    a cratered moon close by on the right; and, further off, a blue world
    with weather, its moon and an ice giant. Those three lie on one line
    with the giant, as the worlds of one sun do, smaller and closer
    together the further they are, and the line crosses the Milky Way's.
    The sun is out of the picture, above and beyond them, so each shows
    its day side as a cap with the night below it, and the rings, which
    face the sun, are the brightest thing here. The giant's cloud tops,
    the blue world's land, sea and weather are pictures painted by their
    winds (see `sky.giant_map`); the air round the two smaller worlds is
    real air."""
    # Only the worlds are rendered; the sky is painted and put behind them
    # when the picture is finished.
    scene.render.film_transparent = True
    # (Starlight: just enough that a night side is not a hole.)
    world(scene, (0.010, 0.014, 0.028), 1.0)
    # Seen from far enough away that nothing is stretched towards the
    # corners: every globe is round.
    camera(scene, (0.0, -80.0, 0.0), (0.0, 0.0, 0.0), ortho=16.4)
    sunward = Vector((-0.12, 0.42, 0.90)).normalized()
    sun(tuple(sunward * 100.0), 4.4, "#fff4e4", angle=0.01)

    def globe(mat, radius, parent=None, at=(0.0, 0.0, 0.0), squash=1.0, segments=96, spin=0.0):
        ball = instance(globe_data("Globe", segments, mat), at, (0.0, 0.0, spin), (radius, radius, radius * squash), parent=parent)
        return ball

    def system(at, tip, roll):
        """A place to hang a planet, its air and its rings: its north pole
        tipped `tip` degrees towards us and rolled `roll` degrees over to
        the right."""
        group = empty(at, name="System")
        group.rotation_mode = "QUATERNION"
        group.rotation_quaternion = Quaternion((0.0, 1.0, 0.0), math.radians(roll)) @ Quaternion((1.0, 0.0, 0.0), math.radians(tip))
        return group

    # --- The giant. Butterscotch and cream, belted with rust, going over
    # to slate blue towards the pole; a red oval storm, and pale ones.
    middle = Vector((-7.0, 20.0, -5.3))
    giant, size, squash = system(middle, 17.5, -20.0), 5.0, 0.93
    detail = scene.render.resolution_x / 1920.0

    def faces(right, above):
        """The point of the giant (on the unit sphere, in its own frame)
        that shows at (right, above) on its disc, in radii from the
        middle of it."""
        local = giant.rotation_quaternion.inverted() @ Vector((right, -math.sqrt(max(0.0, 1.0 - right * right - above * above)), above))
        return Vector((local.x, local.y, local.z / squash)).normalized()

    picture = giant_map(int(8192 * detail), [
        (0.07, "#5f5b52"), (0.12, "#8a7a60"), (0.17, "#b79a6e"), (0.22, "#e2cf9f"), (0.27, "#b3835a"), (0.31, "#d9bf8c"),
        (0.36, "#ecdcb4"), (0.41, "#c89f6e"), (0.44, "#a9774f"), (0.52, "#f3e8c9"), (0.555, "#e9d5a8"), (0.60, "#b9794f"),
        (0.635, "#9a6444"), (0.66, "#c9a070"), (0.72, "#efe1bb"), (0.745, "#c79a66"), (0.78, "#ead9b0"), (0.805, "#b07a52"),
        (0.84, "#d9c49a"), (0.865, "#a8977c"), (0.90, "#b3ae9c"), (0.93, "#8f958f"), (0.965, "#76828a"), (1.00, "#5f6c78"),
    ], storms=[(faces(0.28, 0.76), 0.12, 0.065, 1.2, "#b96a4c", 0.75), (faces(0.60, 0.62), 0.045, 0.03, 0.5, "#f3e8d0", 0.7),
               (faces(0.03, 0.93), 0.05, 0.032, 0.5, "#f0e6d2", 0.7), (faces(0.74, 0.30), 0.04, 0.028, 0.5, "#f3e8d0", 0.7)],
        stains=[("#7d8791", 0.2, 1.3, 0.25)], speed=0.85, churn=0.8, edge=0.035)
    globe(gas_giant("Giant", picture), size, giant, squash=squash, segments=256)
    rings = ring_material("Rings", 1.22, 2.34,
                          [(0.0, "#8a7b66"), (0.22, "#c2b295"), (0.30, "#fff4dc"), (0.60, "#f2e4c6"), (0.68, "#ded3bd"), (1.0, "#cfc6b6")],
                          [(0.0, 0.0), (0.012, 0.10), (0.10, 0.16), (0.205, 0.30), (0.225, 0.86), (0.40, 0.95), (0.585, 0.90), (0.60, 0.06),
                           (0.655, 0.06), (0.67, 0.62), (0.855, 0.66), (0.862, 0.05), (0.874, 0.05), (0.881, 0.60), (0.925, 0.56), (0.933, 0.0),
                           (0.962, 0.0), (0.968, 0.38), (0.978, 0.38), (0.985, 0.0), (1.0, 0.0)],
                          towards=(giant.rotation_quaternion @ Vector((0.0, 0.0, 1.0))).lerp(sunward, 0.5).normalized(), shine=0.3)
    instance(lathe("Rings", [(1.22, 0.0), (2.34, 0.0)], 512, None, (rings,)), scale=size, parent=giant)
    # Its moon keeps to the plane of the rings: just off their tip.
    turn = giant.rotation_quaternion
    icy, grey = cratered("IcyMoon", "#d9dde0", "#9aa3ab", craters=0.6, size=0.7), cratered("GreyMoon", "#9c958a", "#58554f", size=0.8)
    globe(icy, 0.21, at=middle + turn @ Vector((2.58 * size, 0.0, 0.0)), segments=48)

    # --- The moon in the foreground: so close that its craters show, and
    # the low sun along its night edge throws their rims into relief.
    # (Its poles, where the faces of the mesh crowd together, are turned
    # out of sight.)
    globe(cratered("Moon", "#a59e92", "#5a5752", relief=1.6), 3.0, at=(8.05, 0.0, -5.35), segments=1536).rotation_euler = (0.4, math.radians(78.0), 0.3)

    # --- The other worlds of this sun, all in one plane with the giant,
    # which from here is a line: up and to the right from the giant's
    # middle, out of the picture at its top right corner. Each is put a
    # way along that line. (One to a corner, with moons hung between
    # them, they only looked scattered.)
    def along(far, depth):
        return (middle.x + 0.8366 * far, depth, middle.z + 0.5478 * far)

    # The blue world, with weather, and its own small moon.
    blue, wide = system(along(13.33, 30.0), 24.0, 14.0), 1.36
    globe(ocean_world("Blue", ocean_map(int(2048 * detail), seed=2)), wide, blue, segments=128, spin=4.2)
    globe(weather("Weather", weather_map(int(2048 * detail), 0.30, seed=4)), wide * 1.008, blue, segments=128, spin=2.6)
    globe(air("BlueAir", "#74acff", 0.2, radius=wide), wide * 1.07, blue, segments=128)
    globe(grey, 0.16, at=along(11.19, 27.0), segments=48)

    # The ice giant, a long way out.
    ice = system(along(16.64, 40.0), 22.0, 62.0)
    icy_clouds = giant_map(int(2048 * detail), [(0.12, "#9fd4de"), (0.30, "#b4e2e8"), (0.45, "#c9eff0"), (0.58, "#bfe9ee"), (0.72, "#cdf1f2"),
                                                (0.88, "#a9dce6"), (1.0, "#8fcbdb")], speed=0.4, churn=0.7, grain=0.5, edge=0.12, seed=5)
    globe(gas_giant("Ice", icy_clouds), 0.56, ice, squash=0.975, segments=96)
    # (Its colour is its air's: methane swallows the red out of the light
    # on the way down to the clouds and again on the way back.)
    globe(air("IceAir", "#a8e8f4", 0.14, 0.022, 1.13, radius=0.56, soaks=("#6fe0ea", 0.28)), 0.56 * 1.13, ice, squash=0.975, segments=96)

    # (The other galaxy goes where the sky is otherwise empty: top middle.)
    return {"behind": starfield(scene.render.resolution_x, scene.render.resolution_y, spiral=(0.46, 0.88))}


def neon(scene):
    """A dark room hung with neon: rods and hoops of glowing tube on wires,
    near and far, warm colours on one side shading to cold on the other,
    and all of it again in the polished floor."""
    rng = random.Random(8)
    world(scene, srgb("#05060a"), 1.0)
    ground = -3.8

    # Polished concrete: a mirror in some places and a blur in others.
    polished = material("Floor", "#0d0e14", roughness=0.16, coat_weight=0.5, coat_roughness=0.04)
    tree = polished.node_tree
    coords = tree.nodes.new("ShaderNodeTexCoord")
    worn = tree.nodes.new("ShaderNodeTexNoise")
    worn.inputs["Scale"].default_value = 0.45
    worn.inputs["Detail"].default_value = 5.0
    worn.inputs["Roughness"].default_value = 0.6
    fine = tree.nodes.new("ShaderNodeTexNoise")
    fine.inputs["Scale"].default_value = 9.0
    fine.inputs["Detail"].default_value = 3.0
    for node in (worn, fine):
        tree.links.new(coords.outputs["Object"], node.inputs["Vector"])
    tree.links.new(remap(tree, worn.outputs[0], 0.35, 0.65, 0.05, 0.30), principled(polished).inputs["Roughness"])
    ripple = tree.nodes.new("ShaderNodeBump")
    ripple.inputs["Strength"].default_value = 0.05
    ripple.inputs["Distance"].default_value = 0.02
    tree.links.new(fine.outputs[0], ripple.inputs["Height"])
    tree.links.new(ripple.outputs["Normal"], principled(polished).inputs["Normal"])
    floor(polished, size=160.0, z=ground)
    wall = material("Wall", "#16171e", roughness=0.75)
    bump(wall, "noise", scale=3.0, strength=0.15, distance=0.05, detail=5.0)
    mesh_object("Wall", [(-60, 0, -10), (60, 0, -10), (60, 0, 30), (-60, 0, 30)], [(0, 1, 2, 3)], wall, smooth=False).location = (0.0, 28.0, 0.0)

    # From amber on the left through pink and violet to cyan on the right,
    # with the odd tube out of place, and a few plain white.
    spectrum = ["#ffae3d", "#ff6a3d", "#ff2d7a", "#e04bff", "#8a5bff", "#3a7bff", "#22e5ff"]

    def colour(x):
        if rng.random() < 0.07:
            return "#fff1dc"
        return spectrum[max(0, min(6, int(((x + 11.5) / 23.0 + rng.gauss(0.0, 0.16)) * 7.0)))]

    def place():
        """Somewhere in the room; less often right in front of us, where
        whatever the picture is a background for will be."""
        if rng.random() < 0.88:
            return rng.choice((-1.0, 1.0)) * rng.uniform(3.9, 11.5), rng.uniform(-11.0, 23.0)
        return rng.uniform(-3.9, 3.9), rng.uniform(15.0, 24.0)

    rods, hoops, fittings, wires = {}, {}, [], []
    for _ in range(58):
        x, y = place()
        length, top = rng.uniform(1.2, 5.5), rng.uniform(0.5, 7.5)
        low = max(top - length, ground + rng.uniform(0.5, 1.3))
        top = low + length
        rods.setdefault(colour(x), []).append([(x, y, low), (x, y, top)])
        # The ends of a neon tube are capped, and it hangs by its lead.
        fittings += [[(x, y, low - 0.03), (x, y, low + 0.09)], [(x, y, top - 0.09), (x, y, top + 0.03)]]
        wires.append([(x, y, top), (x, y, 14.0)])
    for _ in range(17):
        x, y = place()
        radius, middle, turned = rng.uniform(0.45, 1.5), rng.uniform(-1.4, 3.8), rng.uniform(-0.9, 0.9)
        middle = max(middle, ground + radius + 0.4)
        hoops.setdefault(colour(x), []).append([(x + radius * math.cos(a) * math.cos(turned), y + radius * math.cos(a) * math.sin(turned), middle + radius * math.sin(a))
                                                for a in (TAU * k / 64 for k in range(64))])
        fittings.append([(x - 0.07 * math.cos(turned), y - 0.07 * math.sin(turned), middle + radius), (x + 0.07 * math.cos(turned), y + 0.07 * math.sin(turned), middle + radius)])
        wires.append([(x, y, middle + radius), (x, y, 14.0)])

    # (The glow round each tube is added when the picture is finished: see
    # GRADES. Here the tubes only have to be bright, and they are the only
    # lamps in the room.)
    for tint, paths in rods.items():
        tubes("Rod", paths, 0.036, glow("Neon", tint, 22.0), sides=4, scales=[rng.uniform(0.8, 1.2) for _ in paths])
    for tint, paths in hoops.items():
        tubes("Hoop", paths, 0.036, glow("Neon", tint, 22.0), cyclic=True, sides=4)
    tubes("Fittings", fittings, 0.05, material("Fitting", "#101014", roughness=0.4, metallic=0.6), sides=3)
    tubes("Wires", wires, 0.007, material("Wire", "#0a0a0c", roughness=0.5), sides=1)

    camera(scene, (0.0, -20.0, -0.3), (0.0, 0.0, -0.1), lens=50.0, fstop=0.55, focus=22.0)


# name: (builder, samples for the final render). Glass, glows and thin
# lights take more samples to settle than matte surfaces under big lamps.
SCENES = {
    "dunes": (dunes, 144),
    "silk": (silk, 192),
    "orbs": (orbs, 256),
    "glass": (glass, 320),
    "blocks": (blocks, 192),
    "reef": (reef, 144),
    "forest": (forest, 192),
    "shoal": (shoal, 176),
    "jellies": (jellies, 160),
    "bubbles": (bubbles, 256),
    "tidepool": (tidepool, 176),
    "coral": (coral, 192),
    "sprinkles": (sprinkles, 192),
    "clouds": (clouds, 160),
    "planets": (planets, 256),
    "neon": (neon, 256),
}


# How each picture is finished (see kit.finish): how much its brightest
# parts glow, and so on. Anything not listed gets the defaults.
GRADES = {
    "jellies": {"bloom": 0.55, "threshold": 0.6},
    "forest": {"bloom": 0.2, "threshold": 0.9},
    "coral": {"bloom": 0.2, "threshold": 0.9},
    "neon": {"bloom": 0.45, "threshold": 0.8},
    "planets": {"bloom": 0.4, "threshold": 0.85, "grain": 0.006},
    "glass": {"bloom": 0.4},
    "bubbles": {"bloom": 0.25},
    "tidepool": {"bloom": 0.35, "threshold": 0.85},
    "blocks": {"bloom": 0.3},
    "silk": {"bloom": 0.2},
    "orbs": {"bloom": 0.15},
    "clouds": {"bloom": 0.15, "settle": 1.0},
    "sprinkles": {"bloom": 0.12},
    "dunes": {"bloom": 0.1},
    "reef": {"bloom": 0.05},
}


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    names, draft, out, forced, raw = [], False, None, None, {}
    i = 0
    while i < len(argv):
        if argv[i] == "--scene":
            names.append(argv[i + 1])
            i += 2
        elif argv[i] == "--draft":
            draft = True
            i += 1
        elif argv[i] == "--out":
            out = argv[i + 1]
            i += 2
        elif argv[i] == "--samples":
            forced = int(argv[i + 1])
            i += 2
        elif argv[i] in ("--keep-render", "--from-kept"):
            # (Keep the linear render beside the picture, or start from
            # one kept there instead of rendering again: see kit.finish.)
            raw["keep" if argv[i] == "--keep-render" else "kept"] = True
            i += 1
        else:
            raise SystemExit(f"unknown argument {argv[i]}")
    here = os.path.dirname(os.path.abspath(__file__))
    out = out or os.path.join(here, "..", "..", "assets", "backgrounds")
    os.makedirs(out, exist_ok=True)
    for name in names or list(SCENES):
        build, final_samples = SCENES[name]
        width, height, samples = (960, 600, 64) if draft else (1920, 1200, final_samples)
        samples = forced or samples
        scene = reset(samples, width, height)
        # (A scene may hand back settings of its own for the finishing:
        # the stars to put behind it, say.)
        extra = build(scene) or {}
        path = os.path.join(out, f"{name}.png" if draft else f"{name}.webp")
        finish(scene, path, **{**GRADES.get(name, {}), **extra, **raw})
        print(f"rendered {name} -> {path}")


main()
