"""Building blocks for Heartkelp's Blender art: colour, materials, meshes,
lights and cameras.

Everything is generated in code. Nothing here loads a texture, a model or a
.blend file, so every picture can be rebuilt or restyled from source.

Colours can be written the way they look on screen ("#rrggbb"); `srgb`
converts them to the linear values Blender works in. With the Standard
view transform an emission of strength 1 then comes out as exactly that
colour, which makes painted backdrops predictable.
"""

import math
import random

import bpy
from mathutils import Matrix, Quaternion, Vector

TAU = math.tau


# --- Colour -----------------------------------------------------------------

def srgb(value):
    """A colour as scene-linear RGB: "#rrggbb", or an already linear tuple."""
    if isinstance(value, str):
        h = value.lstrip("#")
        channels = [int(h[i:i + 2], 16) / 255.0 for i in (0, 2, 4)]
        return tuple(c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4 for c in channels)
    return tuple(value)[:3]


def rgba(value, alpha=1.0):
    return (*srgb(value), alpha)


# --- Scene ------------------------------------------------------------------

def reset(samples, width, height, transparent=False):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    cycles = scene.cycles
    cycles.device = "CPU"
    cycles.samples = samples
    cycles.use_denoising = True
    try:
        cycles.denoiser = "OPENIMAGEDENOISE"
    except TypeError:
        pass
    cycles.max_bounces = 8
    # Glows, light rays and jellyfish are stacks of see-through surfaces.
    cycles.transparent_max_bounces = 32
    cycles.caustics_reflective = False
    cycles.caustics_refractive = False
    render = scene.render
    render.resolution_x = width
    render.resolution_y = height
    render.resolution_percentage = 100
    render.film_transparent = transparent
    # With a transparent film, glass should be see-through in the alpha too.
    cycles.film_transparent_glass = transparent
    # Dithering hides banding in the smooth gradients these are made of.
    render.dither_intensity = 1.0
    scene.view_settings.view_transform = "Standard"
    try:
        scene.view_settings.look = "None"
    except TypeError:
        pass
    scene.world = bpy.data.worlds.new("World")
    return scene


# --- Finishing ----------------------------------------------------------------

def blur(image, radius):
    """Three box blurs with running sums: close to a Gaussian, and the
    cost does not depend on the radius."""
    import numpy as np
    r = max(1, int(round(radius)))
    for _ in range(3):
        for axis in (0, 1):
            pad = [(0, 0)] * image.ndim
            pad[axis] = (r + 1, r)
            sums = np.cumsum(np.pad(image, pad, mode="edge"), axis=axis, dtype=np.float64)
            hi = np.take(sums, range(2 * r + 1, sums.shape[axis]), axis=axis)
            lo = np.take(sums, range(0, sums.shape[axis] - 2 * r - 1), axis=axis)
            image = ((hi - lo) / (2 * r + 1)).astype(np.float32)
    return image


def _settled(rgb, coverage, radius, grit=1e-3):
    """The coverage of a transparent render with the renderer's noise
    taken out of it. The denoiser cleans the colours and leaves the
    coverage as it fell, so the thin edge of a cloud is covered a little
    differently in every pixel, and against a bright sky that is grit all
    along it. The colours are the guide: within a few pixels, coverage is
    taken to rise and fall with brightness (a guided filter). So an edge
    stays where it is, and only what the colours know nothing about is
    smoothed away."""
    import numpy as np
    guide = rgb.max(axis=2, keepdims=True)
    mean_guide, mean_cover = blur(guide, radius), blur(coverage, radius)
    spread = blur(guide * guide, radius) - mean_guide * mean_guide
    together = blur(guide * coverage, radius) - mean_guide * mean_cover
    slope = together / (spread + grit)
    return np.clip(blur(slope, radius) * guide + blur(mean_cover - slope * mean_guide, radius), 0.0, 1.0)


def finish(scene, path, bloom=0.3, threshold=0.75, shoulder=0.72, contrast=0.0, saturation=1.0, quality=90, behind=None, grain=0.0, settle=0.0,
           keep=False, kept=False):
    """Render, then do what a camera and a darkroom would: let the brightest
    parts glow into what is around them, roll the highlights off instead of
    clipping them, and save.

    The render is taken as linear light (an EXR), so lamps, glints and
    glowing things brighter than white still have their real brightness
    here, which is what gives the glow something to work with.

    `behind` is a picture (rows from the bottom, linear light) to show
    wherever the render is empty, for a scene rendered on a transparent
    film: a sky of stars goes in here, so that neither the renderer's
    pixel filter nor its denoiser gets to smear them. `grain` is the
    grain of film (0.015 is fine-grained): a render with none at all is
    cleaner than any photograph, and looks it. `settle` (pixels, at full
    size) takes the noise out of the render's coverage first, for fog,
    whose thin edges are otherwise peppered against what is behind them.

    `keep` leaves the linear render beside the picture (`path` + ".exr"),
    and `kept` starts from one left there instead of rendering: for a
    scene that takes most of an hour, what is painted behind it and how
    it is finished can then be changed in the time it takes to build it.
    """
    import os
    import numpy as np
    alpha = scene.render.film_transparent
    raw = path + ".exr"
    settings = scene.render.image_settings
    settings.file_format = "OPEN_EXR"
    settings.color_mode = "RGBA" if alpha else "RGB"
    settings.color_depth = "32"
    scene.render.filepath = raw
    if not (kept and os.path.exists(raw)):
        bpy.ops.render.render(write_still=True)

    source = bpy.data.images.load(raw)
    w, h = source.size
    pixels = np.empty(w * h * 4, dtype=np.float32)
    source.pixels.foreach_get(pixels)
    pixels = pixels.reshape(h, w, 4)
    rgb, coverage = np.maximum(pixels[:, :, :3], 0.0), pixels[:, :, 3:4].copy()
    if behind is not None:
        if settle > 0.0:
            coverage = _settled(rgb, coverage, settle * w / 1920.0)
        rgb = rgb + (1.0 - np.clip(coverage, 0.0, 1.0)) * behind
        coverage, alpha = np.ones_like(coverage), False

    if bloom > 0.0:
        # Only what is brighter than `threshold` glows; how much, by how far
        # over it is.
        peak = rgb.max(axis=2, keepdims=True)
        bright = rgb * np.clip((peak - threshold) / max(threshold, 1e-3), 0.0, 4.0) / np.maximum(peak, 1e-4)
        unit = w / 1920.0
        haze = sum(weight * blur(bright, radius * unit) for radius, weight in ((3.0, 0.35), (10.0, 0.3), (28.0, 0.22), (70.0, 0.13)))
        rgb = rgb + bloom * haze
        if alpha:
            # Glow spills past the object's edge; the edge has to let it.
            coverage = np.clip(np.maximum(coverage, bloom * haze.max(axis=2, keepdims=True)), 0.0, 1.0)

    if alpha:
        rgb = rgb / np.maximum(coverage, 1e-4)
    # Highlights: unchanged below the shoulder, eased into white above it.
    over = np.maximum(rgb - shoulder, 0.0)
    rgb = np.where(rgb <= shoulder, rgb, shoulder + (1.0 - shoulder) * (1.0 - np.exp(-over / (1.0 - shoulder))))
    # To what the screen shows.
    rgb = np.where(rgb <= 0.0031308, rgb * 12.92, 1.055 * np.power(np.maximum(rgb, 1e-8), 1.0 / 2.4) - 0.055)
    if contrast != 0.0:
        rgb = np.clip(rgb + contrast * (rgb - 0.5) * (1.0 - np.abs(2.0 * rgb - 1.0)) * 2.0, 0.0, 1.0)
    if saturation != 1.0:
        grey = (rgb * np.array([0.2126, 0.7152, 0.0722], dtype=np.float32)).sum(axis=2, keepdims=True)
        rgb = np.clip(grey + (rgb - grey) * saturation, 0.0, 1.0)
    rng = np.random.default_rng(7)
    if grain > 0.0:
        # Finer in the highlights than in the shadows and mid-tones, as on film.
        speck = rng.normal(0.0, grain, rgb.shape[:2] + (1,)).astype(np.float32)
        rgb = np.clip(rgb + speck * (1.0 - 0.6 * rgb), 0.0, 1.0)
    # A breath of noise, so smooth gradients do not band in eight bits.
    rgb = np.clip(rgb + (rng.random(rgb.shape, dtype=np.float32) - 0.5) / 255.0, 0.0, 1.0)

    out = bpy.data.images.new("Finished", w, h, alpha=alpha)
    flat = np.concatenate([rgb, coverage if alpha else np.ones_like(coverage)], axis=2).astype(np.float32)
    out.pixels.foreach_set(flat.ravel())
    out.file_format = "PNG" if path.lower().endswith(".png") else "WEBP"
    out.filepath_raw = path
    try:
        out.save(quality=quality)
    except TypeError:
        out.save()
    bpy.data.images.remove(source)
    bpy.data.images.remove(out)
    if not (keep or kept):
        os.remove(raw)


def tree_of(datablock):
    """The node tree of a material or world. Blender 5 always has one;
    older versions need `use_nodes` switched on first (it goes away in 6)."""
    if datablock.node_tree is None:
        datablock.use_nodes = True
    return datablock.node_tree


def world(scene, color, strength=1.0):
    tree = tree_of(scene.world)
    background = tree.nodes.get("Background")
    if background is None:
        tree.nodes.clear()
        background = tree.nodes.new("ShaderNodeBackground")
        out = tree.nodes.new("ShaderNodeOutputWorld")
        tree.links.new(background.outputs[0], out.inputs[0])
    background.inputs[0].default_value = rgba(color)
    background.inputs[1].default_value = strength


def sky_light(scene, stops, strength=1.0):
    """Light from all round whose colour runs through `stops` from straight
    down (0) to straight up (1): the glow of a horizon below and the blue
    overhead, or the bright surface above a diver and the dark under them."""
    tree = tree_of(scene.world)
    tree.nodes.clear()
    coords = tree.nodes.new("ShaderNodeTexCoord")
    split = tree.nodes.new("ShaderNodeSeparateXYZ")
    tree.links.new(coords.outputs["Generated"], split.inputs[0])
    ramp = color_ramp(tree, stops)
    tree.links.new(remap(tree, split.outputs["Z"], -1.0, 1.0), ramp.inputs[0])
    background = tree.nodes.new("ShaderNodeBackground")
    background.inputs[1].default_value = strength
    tree.links.new(ramp.outputs["Color"], background.inputs[0])
    out = tree.nodes.new("ShaderNodeOutputWorld")
    tree.links.new(background.outputs[0], out.inputs[0])


# --- Shader plumbing ----------------------------------------------------------

def coordinate(tree, axis="Z", space="Object"):
    """One axis of a texture coordinate. `space` is an output of the
    Texture Coordinate node ("Object", "Generated", ...) or "World"."""
    separate = tree.nodes.new("ShaderNodeSeparateXYZ")
    if space == "World":
        geometry = tree.nodes.new("ShaderNodeNewGeometry")
        tree.links.new(geometry.outputs["Position"], separate.inputs[0])
    else:
        coords = tree.nodes.new("ShaderNodeTexCoord")
        tree.links.new(coords.outputs[space], separate.inputs[0])
    return separate.outputs[axis]


def remap(tree, socket, lo, hi, to_lo=0.0, to_hi=1.0):
    """Map lo..hi to to_lo..to_hi, clamped."""
    node = tree.nodes.new("ShaderNodeMapRange")
    node.clamp = True
    node.inputs["From Min"].default_value = lo
    node.inputs["From Max"].default_value = hi
    node.inputs["To Min"].default_value = to_lo
    node.inputs["To Max"].default_value = to_hi
    tree.links.new(socket, node.inputs["Value"])
    return node.outputs["Result"]


def math_node(tree, operation, a, b=None):
    node = tree.nodes.new("ShaderNodeMath")
    node.operation = operation
    for index, value in enumerate((a, b)):
        if value is None:
            continue
        if isinstance(value, (int, float)):
            node.inputs[index].default_value = value
        else:
            tree.links.new(value, node.inputs[index])
    return node.outputs[0]


def mix_color(tree, factor, a, b):
    """A colour between `a` and `b`. Each of the three may be a socket or
    a plain value."""
    node = tree.nodes.new("ShaderNodeMix")
    node.data_type = "RGBA"
    colors = [socket for socket in node.inputs if socket.type == "RGBA"]
    amount = next(socket for socket in node.inputs if socket.type == "VALUE")
    for socket, value in ((amount, factor), (colors[0], a), (colors[1], b)):
        if isinstance(value, (int, float)):
            socket.default_value = value
        elif isinstance(value, (str, tuple)):
            socket.default_value = rgba(value)
        else:
            tree.links.new(value, socket)
    return next(socket for socket in node.outputs if socket.type == "RGBA")


def color_ramp(tree, stops, interpolation="EASE"):
    """A colour ramp through `stops`: [(position, colour), ...], in order."""
    node = tree.nodes.new("ShaderNodeValToRGB")
    ramp = node.color_ramp
    ramp.interpolation = interpolation
    first, last = ramp.elements[0], ramp.elements[1]
    first.position, first.color = stops[0][0], rgba(stops[0][1])
    last.position, last.color = stops[-1][0], rgba(stops[-1][1])
    for position, color in stops[1:-1]:
        ramp.elements.new(position).color = rgba(color)
    return node


def surface_of(mat):
    """The material's output node and the socket now feeding its surface."""
    tree = mat.node_tree
    out = next(n for n in tree.nodes if n.type == "OUTPUT_MATERIAL")
    links = out.inputs["Surface"].links
    return out, (links[0].from_socket if links else None)


def factor_output(node):
    """The greyscale output of a texture node, whatever this version calls it."""
    for name in ("Fac", "Factor", "Distance"):
        if name in node.outputs:
            return node.outputs[name]
    return node.outputs[0]


# --- Materials --------------------------------------------------------------

def material(name, color, roughness=0.5, metallic=0.0, **inputs):
    """A Principled material. Extra keyword arguments set inputs by name,
    with underscores for spaces: sheen_weight=0.5, coat_weight=1.0, ..."""
    m = bpy.data.materials.new(name)
    tree = tree_of(m)
    shader = tree.nodes.get("Principled BSDF")
    if shader is None:
        tree.nodes.clear()
        shader = tree.nodes.new("ShaderNodeBsdfPrincipled")
        out = tree.nodes.new("ShaderNodeOutputMaterial")
        tree.links.new(shader.outputs[0], out.inputs[0])
    shader.inputs["Base Color"].default_value = rgba(color)
    shader.inputs["Roughness"].default_value = roughness
    shader.inputs["Metallic"].default_value = metallic
    for key, value in inputs.items():
        socket = shader.inputs[key.replace("_", " ").title().replace("Ior", "IOR")]
        if socket.type == "RGBA":
            value = rgba(value)
        socket.default_value = value
    return m


def principled(mat):
    return mat.node_tree.nodes.get("Principled BSDF")


def gradient(mat, stops, axis="Z", lo=0.0, hi=1.0, space="Object", interpolation="EASE", into="Base Color"):
    """Run a Principled input through `stops` along one axis of the object
    (or of the world, with space="World")."""
    tree = mat.node_tree
    ramp = color_ramp(tree, stops, interpolation)
    tree.links.new(remap(tree, coordinate(tree, axis, space), lo, hi), ramp.inputs[0])
    tree.links.new(ramp.outputs["Color"], principled(mat).inputs[into])
    return ramp.outputs["Color"]


def translucent(mat, amount=0.5, color=None):
    """Let light through from behind, the way a leaf does."""
    tree = mat.node_tree
    out, surface = surface_of(mat)
    through = tree.nodes.new("ShaderNodeBsdfTranslucent")
    base = principled(mat).inputs["Base Color"]
    if color is not None:
        through.inputs["Color"].default_value = rgba(color)
    elif base.links:
        tree.links.new(base.links[0].from_socket, through.inputs["Color"])
    else:
        through.inputs["Color"].default_value = base.default_value
    mix = tree.nodes.new("ShaderNodeMixShader")
    mix.inputs[0].default_value = amount
    tree.links.new(surface, mix.inputs[1])
    tree.links.new(through.outputs[0], mix.inputs[2])
    tree.links.new(mix.outputs[0], out.inputs["Surface"])


def fog(mat, color, near, far, amount=1.0):
    """Fade the material into `color` with distance from the camera: depth
    without the cost (and the noise) of a real volume."""
    tree = mat.node_tree
    out, surface = surface_of(mat)
    view = tree.nodes.new("ShaderNodeCameraData")
    factor = remap(tree, view.outputs["View Z Depth"], near, far, 0.0, amount)
    haze = tree.nodes.new("ShaderNodeEmission")
    haze.inputs["Color"].default_value = rgba(color)
    mix = tree.nodes.new("ShaderNodeMixShader")
    tree.links.new(factor, mix.inputs[0])
    tree.links.new(surface, mix.inputs[1])
    tree.links.new(haze.outputs[0], mix.inputs[2])
    tree.links.new(mix.outputs[0], out.inputs["Surface"])


def bump(mat, texture="noise", scale=5.0, strength=0.5, distance=0.1, detail=2.0):
    """Surface relief from a procedural texture: "noise", "voronoi" or "wave"."""
    tree = mat.node_tree
    kind = {"noise": "ShaderNodeTexNoise", "voronoi": "ShaderNodeTexVoronoi", "wave": "ShaderNodeTexWave"}[texture]
    tex = tree.nodes.new(kind)
    coords = tree.nodes.new("ShaderNodeTexCoord")
    tree.links.new(coords.outputs["Object"], tex.inputs["Vector"])
    tex.inputs["Scale"].default_value = scale
    if "Detail" in tex.inputs:
        tex.inputs["Detail"].default_value = detail
    node = tree.nodes.new("ShaderNodeBump")
    node.inputs["Strength"].default_value = strength
    node.inputs["Distance"].default_value = distance
    tree.links.new(factor_output(tex), node.inputs["Height"])
    tree.links.new(node.outputs["Normal"], principled(mat).inputs["Normal"])
    return tex


def caustics(mat, color="#e6fdff", strength=0.4, scale=1.1, wander=1.3):
    """The bright net sunlight draws through shallow water, laid over the
    material from above (world X and Y), so it runs unbroken across every
    object that has it."""
    tree = mat.node_tree
    out, surface = surface_of(mat)
    geometry = tree.nodes.new("ShaderNodeNewGeometry")

    def net(cells, warp, seed):
        noise = tree.nodes.new("ShaderNodeTexNoise")
        noise.inputs["Scale"].default_value = cells * 0.45
        tree.links.new(geometry.outputs["Position"], noise.inputs["Vector"])
        bend = tree.nodes.new("ShaderNodeVectorMath")
        bend.operation = "SCALE"
        tree.links.new(noise.outputs["Color"], bend.inputs[0])
        bend.inputs["Scale"].default_value = warp
        shift = tree.nodes.new("ShaderNodeVectorMath")
        shift.operation = "ADD"
        tree.links.new(geometry.outputs["Position"], shift.inputs[0])
        tree.links.new(bend.outputs[0], shift.inputs[1])
        offset = tree.nodes.new("ShaderNodeVectorMath")
        offset.operation = "ADD"
        tree.links.new(shift.outputs[0], offset.inputs[0])
        offset.inputs[1].default_value = (seed * 7.3, seed * 3.1, 0.0)
        cellular = tree.nodes.new("ShaderNodeTexVoronoi")
        cellular.voronoi_dimensions = "2D"
        cellular.feature = "DISTANCE_TO_EDGE"
        cellular.inputs["Scale"].default_value = cells
        tree.links.new(offset.outputs[0], cellular.inputs["Vector"])
        # Near a cell edge: bright. A little way off: nothing.
        line = remap(tree, cellular.outputs["Distance"], 0.0, 0.13, 1.0, 0.0)
        return math_node(tree, "POWER", line, 3.0)

    both = math_node(tree, "ADD", net(scale, wander, 0.0), math_node(tree, "MULTIPLY", net(scale * 1.9, wander * 0.6, 1.0), 0.5))
    light = tree.nodes.new("ShaderNodeEmission")
    light.inputs["Color"].default_value = rgba(color)
    tree.links.new(math_node(tree, "MULTIPLY", both, strength), light.inputs["Strength"])
    add = tree.nodes.new("ShaderNodeAddShader")
    tree.links.new(surface, add.inputs[0])
    tree.links.new(light.outputs[0], add.inputs[1])
    tree.links.new(add.outputs[0], out.inputs["Surface"])


def glow(name, color, strength=1.0):
    """Plain light: an emission shader."""
    m = bpy.data.materials.new(name)
    tree = tree_of(m)
    tree.nodes.clear()
    emission = tree.nodes.new("ShaderNodeEmission")
    emission.inputs["Color"].default_value = rgba(color)
    emission.inputs["Strength"].default_value = strength
    out = tree.nodes.new("ShaderNodeOutputMaterial")
    tree.links.new(emission.outputs[0], out.inputs["Surface"])
    return m


def glow_gradient(name, stops, axis="Z", lo=0.0, hi=1.0, strength=1.0, space="Object", interpolation="EASE"):
    """Light whose colour runs through `stops` along an axis: a painted sky."""
    m = glow(name, "#000000", strength)
    tree = m.node_tree
    ramp = color_ramp(tree, stops, interpolation)
    tree.links.new(remap(tree, coordinate(tree, axis, space), lo, hi), ramp.inputs[0])
    emission = next(n for n in tree.nodes if n.type == "EMISSION")
    tree.links.new(ramp.outputs["Color"], emission.inputs["Color"])
    return m


def see_through(tree, shader_socket, alpha_socket):
    """Mix `shader_socket` over nothing by `alpha_socket` and send the
    result to the material output."""
    out = next(n for n in tree.nodes if n.type == "OUTPUT_MATERIAL")
    clear = tree.nodes.new("ShaderNodeBsdfTransparent")
    mix = tree.nodes.new("ShaderNodeMixShader")
    if isinstance(alpha_socket, (int, float)):
        mix.inputs[0].default_value = alpha_socket
    else:
        tree.links.new(alpha_socket, mix.inputs[0])
    tree.links.new(clear.outputs[0], mix.inputs[1])
    tree.links.new(shader_socket, mix.inputs[2])
    tree.links.new(mix.outputs[0], out.inputs["Surface"])


def halo(name, color, strength=1.0, alpha=0.3, power=2.0):
    """Light that is strongest in the middle of the object and gone at one
    unit from it: put it on a disc for a soft glow."""
    m = glow(name, color, strength)
    tree = m.node_tree
    coords = tree.nodes.new("ShaderNodeTexCoord")
    falloff = tree.nodes.new("ShaderNodeTexGradient")
    falloff.gradient_type = "SPHERICAL"
    tree.links.new(coords.outputs["Object"], falloff.inputs["Vector"])
    shaped = math_node(tree, "POWER", factor_output(falloff), power)
    emission = next(n for n in tree.nodes if n.type == "EMISSION")
    see_through(tree, emission.outputs[0], math_node(tree, "MULTIPLY", shaped, alpha))
    return m


# --- Objects, cameras, lights ---------------------------------------------------

def link(obj):
    bpy.context.scene.collection.objects.link(obj)
    return obj


def aim(obj, target):
    direction = Vector(target) - obj.location
    obj.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()


def facing(forward, up=(0.0, 0.0, 1.0)):
    """The rotation that points local +X along `forward`, with local +Z as
    close to `up` as it can be."""
    x = Vector(forward).normalized()
    y = Vector(up).cross(x)
    if y.length < 1e-6:
        y = Vector((0.0, 1.0, 0.0)).cross(x)
    if y.length < 1e-6:
        y = Vector((1.0, 0.0, 0.0)).cross(x)
    y.normalize()
    z = x.cross(y)
    return Matrix((x, y, z)).transposed().to_quaternion()


def camera(scene, location, target, lens=50.0, ortho=None, fstop=None, focus=None):
    data = bpy.data.cameras.new("Camera")
    if ortho is not None:
        data.type = "ORTHO"
        data.ortho_scale = ortho
    else:
        data.lens = lens
    obj = link(bpy.data.objects.new("Camera", data))
    obj.location = location
    aim(obj, target)
    if fstop is not None:
        data.dof.use_dof = True
        data.dof.aperture_fstop = fstop
        data.dof.focus_distance = focus if focus is not None else (Vector(target) - Vector(location)).length
    scene.camera = obj
    return obj


def area_light(location, target, energy, size, color=(1.0, 1.0, 1.0), size_y=None, round=False):
    """A lamp with a face: square, `size` by `size_y`, or with `round` a
    disc (what shows up as the highlight in anything shiny)."""
    data = bpy.data.lights.new("Area", "AREA")
    data.energy = energy
    data.color = srgb(color)
    data.size = size
    if round:
        data.shape = "DISK"
    elif size_y is not None:
        data.shape = "RECTANGLE"
        data.size_y = size_y
    obj = link(bpy.data.objects.new("Area", data))
    obj.location = location
    aim(obj, target)
    return obj


def sun(direction_from, strength, color=(1.0, 1.0, 1.0), angle=0.2):
    data = bpy.data.lights.new("Sun", "SUN")
    data.energy = strength
    data.color = srgb(color)
    data.angle = angle
    obj = link(bpy.data.objects.new("Sun", data))
    obj.location = direction_from
    aim(obj, (0.0, 0.0, 0.0))
    return obj


def empty(location=(0.0, 0.0, 0.0), rotation=(0.0, 0.0, 0.0), scale=1.0, name="Group"):
    """A parent to move, turn and size a group of objects as one."""
    obj = link(bpy.data.objects.new(name, None))
    obj.location = location
    obj.rotation_euler = rotation
    obj.scale = (scale, scale, scale) if isinstance(scale, (int, float)) else scale
    return obj


# --- Meshes -----------------------------------------------------------------

def mesh_data(name, verts, faces, mats=(), smooth=True, edges=()):
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([tuple(v) for v in verts], list(edges), list(faces))
    mesh.update()
    if smooth and faces:
        mesh.shade_smooth()
    for mat in mats if isinstance(mats, (tuple, list)) else (mats,):
        mesh.materials.append(mat)
    return mesh


def mesh_object(name, verts, faces, mats=(), smooth=True, edges=()):
    return link(bpy.data.objects.new(name, mesh_data(name, verts, faces, mats, smooth, edges)))


def instance(data, location=(0.0, 0.0, 0.0), rotation=None, scale=1.0, name=None, parent=None):
    """Another object sharing `data` (a mesh, curve or metaball)."""
    obj = link(bpy.data.objects.new(name or data.name, data))
    obj.location = location
    if isinstance(rotation, Quaternion):
        obj.rotation_mode = "QUATERNION"
        obj.rotation_quaternion = rotation
    elif rotation is not None:
        obj.rotation_euler = rotation
    obj.scale = (scale, scale, scale) if isinstance(scale, (int, float)) else scale
    if parent is not None:
        obj.parent = parent
    return obj


def surface(name, size, steps, height, mat):
    """A smooth sheet over [-size, size]^2 with z = height(x, y)."""
    verts = []
    for j in range(steps + 1):
        y = -size + 2.0 * size * j / steps
        for i in range(steps + 1):
            x = -size + 2.0 * size * i / steps
            verts.append((x, y, height(x, y)))
    row = steps + 1
    faces = [
        (j * row + i, j * row + i + 1, (j + 1) * row + i + 1, (j + 1) * row + i)
        for j in range(steps)
        for i in range(steps)
    ]
    return mesh_object(name, verts, faces, mat)


def sphere(location, radius, mat, segments=96):
    bpy.ops.mesh.primitive_uv_sphere_add(segments=segments, ring_count=segments // 2, radius=radius, location=location)
    obj = bpy.context.active_object
    bpy.ops.object.shade_smooth()
    obj.data.materials.append(mat)
    return obj


def ball_data(name="Ball", subdivisions=3, mat=None):
    """A unit sphere's mesh, for sharing between many `instance`s."""
    bpy.ops.mesh.primitive_ico_sphere_add(subdivisions=subdivisions, radius=1.0)
    obj = bpy.context.active_object
    bpy.ops.object.shade_smooth()
    data = obj.data
    data.name = name
    if mat is not None:
        data.materials.append(mat)
    bpy.data.objects.remove(obj)
    return data


def globe_data(name="Globe", segments=96, mat=None):
    """A unit sphere's mesh with its poles on Z, `segments` faces round the
    middle and half as many from pole to pole. Written straight into the
    mesh, so a million faces take a second (the operator that adds a
    sphere takes minutes over a few hundred segments)."""
    import numpy as np
    rings = segments // 2
    tilt = np.pi * np.arange(1, rings) / rings
    turn = TAU * np.arange(segments) / segments
    co = np.empty((rings - 1, segments, 3))
    co[..., 0] = np.sin(tilt)[:, None] * np.cos(turn)[None, :]
    co[..., 1] = np.sin(tilt)[:, None] * np.sin(turn)[None, :]
    co[..., 2] = np.cos(tilt)[:, None]
    co = np.concatenate([co.reshape(-1, 3), [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0]]])
    top, bottom = len(co) - 2, len(co) - 1
    i, j = np.meshgrid(np.arange(rings - 2), np.arange(segments), indexing="ij")
    east = (j + 1) % segments
    quads = np.stack([i * segments + j, (i + 1) * segments + j, (i + 1) * segments + east, i * segments + east], axis=-1).reshape(-1, 4)
    j = np.arange(segments)
    east, last = (j + 1) % segments, (rings - 2) * segments
    caps = np.concatenate([np.stack([np.full(segments, top), j, east], axis=-1), np.stack([np.full(segments, bottom), last + east, last + j], axis=-1)])
    mesh = bpy.data.meshes.new(name)
    mesh.vertices.add(len(co))
    mesh.vertices.foreach_set("co", co.ravel())
    mesh.loops.add(quads.size + caps.size)
    mesh.loops.foreach_set("vertex_index", np.concatenate([quads.ravel(), caps.ravel()]))
    mesh.polygons.add(len(quads) + len(caps))
    mesh.polygons.foreach_set("loop_start", np.concatenate([np.arange(len(quads)) * 4, quads.size + np.arange(len(caps)) * 3]))
    mesh.polygons.foreach_set("loop_total", np.concatenate([np.full(len(quads), 4), np.full(len(caps), 3)]))
    mesh.update(calc_edges=True)
    mesh.shade_smooth()
    if mat is not None:
        mesh.materials.append(mat)
    return mesh


def torus(location, major, minor, mat, rotation=(0.0, 0.0, 0.0), segments=128):
    bpy.ops.mesh.primitive_torus_add(
        major_radius=major, minor_radius=minor, major_segments=segments, minor_segments=max(8, segments // 3),
        location=location, rotation=rotation,
    )
    obj = bpy.context.active_object
    bpy.ops.object.shade_smooth()
    obj.data.materials.append(mat)
    return obj


def rounded_box(location, size, mat, bevel=0.12, rotation=(0.0, 0.0, 0.0)):
    bpy.ops.mesh.primitive_cube_add(size=1.0, location=location, rotation=rotation)
    obj = bpy.context.active_object
    obj.scale = size
    bpy.ops.object.transform_apply(scale=True)
    mod = obj.modifiers.new("Bevel", "BEVEL")
    mod.width = bevel
    mod.segments = 12
    bpy.ops.object.shade_smooth()
    obj.data.materials.append(mat)
    return obj


def floor(mat, size=40.0, z=0.0):
    bpy.ops.mesh.primitive_plane_add(size=size, location=(0.0, 0.0, z))
    obj = bpy.context.active_object
    obj.data.materials.append(mat)
    return obj


def sheet(name, edge, z, mat, turn, far=-30.0, span=26.0, steps=240, thickness=0.10):
    """A flat sheet of card covering everything below the curve v = edge(u),
    then turned by `turn` radians: the building block of a paper-cut scene."""
    us = [-span + 2.0 * span * i / steps for i in range(steps + 1)]
    outline = [(u, edge(u), z) for u in us] + [(span, far, z), (-span, far, z)]
    obj = mesh_object(name, outline, [tuple(range(len(outline)))], mat, smooth=False)
    obj.rotation_euler = (0.0, 0.0, turn)
    solid = obj.modifiers.new("Solidify", "SOLIDIFY")
    solid.thickness = thickness
    solid.offset = 1.0
    return obj


def lathe(name, profile, segments=32, shape=None, mats=()):
    """Mesh data for a surface of revolution about Z. `profile` is a list of
    (radius, z); a radius of 0 closes the surface to a point. `shape(u, phi)`
    may scale the radius, u running 0..1 along the profile, for outlines
    that are not round."""
    verts, rings, faces = [], [], []
    count = len(profile)
    for i, (radius, z) in enumerate(profile):
        if radius <= 1e-7:
            rings.append([len(verts)])
            verts.append((0.0, 0.0, z))
            continue
        ring = []
        for s in range(segments):
            phi = TAU * s / segments
            k = shape(i / (count - 1), phi) if shape else 1.0
            ring.append(len(verts))
            verts.append((radius * k * math.cos(phi), radius * k * math.sin(phi), z))
        rings.append(ring)
    for a, b in zip(rings, rings[1:]):
        if len(a) == 1 and len(b) == 1:
            continue
        for s in range(segments):
            t = (s + 1) % segments
            if len(a) == 1:
                faces.append((a[0], b[s], b[t]))
            elif len(b) == 1:
                faces.append((a[s], b[0], a[t]))
            else:
                faces.append((a[s], b[s], b[t], a[t]))
    return mesh_data(name, verts, faces, mats)


def capsule(name, radius, length, mat=None, segments=14, rings=5):
    """Mesh data for a pill lying along Z, `length` from tip to tip."""
    half = max(length / 2.0 - radius, 0.0)
    profile = []
    for i in range(rings + 1):
        a = math.pi / 2.0 * i / rings
        profile.append((radius * math.sin(a), half + radius * math.cos(a)))
    for i in range(rings + 1):
        a = math.pi / 2.0 * (1.0 - i / rings)
        profile.append((radius * math.sin(a), -half - radius * math.cos(a)))
    return lathe(name, profile, segments, mats=(mat,) if mat else ())


def ribbon(name, centers, sides, widths, mats=(), crease=None, normals=None):
    """Mesh data for a strip along `centers`. At each point it reaches
    `widths[i]` either way along `sides[i]`; with `crease` and `normals`
    the middle is lifted by crease[i] along normals[i], giving it a spine."""
    verts, faces = [], []
    for i, (c, s, w) in enumerate(zip(centers, sides, widths)):
        c, s = Vector(c), Vector(s)
        mid = c + (Vector(normals[i]) * crease[i] if crease is not None else Vector())
        verts += [c - s * w, mid, c + s * w]
    for i in range(len(centers) - 1):
        a, b = i * 3, (i + 1) * 3
        faces += [(a, a + 1, b + 1, b), (a + 1, a + 2, b + 2, b + 1)]
    return mesh_data(name, verts, faces, mats)


def smooth_path(points, per=10, cyclic=False):
    """A curve through `points` (Catmull-Rom), as a dense list of points."""
    pts = [Vector(p) for p in points]
    n = len(pts)
    if n < 3:
        return pts
    out = []
    for i in range(n if cyclic else n - 1):
        p1, p2 = pts[i], pts[(i + 1) % n]
        p0 = pts[(i - 1) % n] if (cyclic or i > 0) else p1 * 2 - p2
        p3 = pts[(i + 2) % n] if (cyclic or i + 2 < n) else p2 * 2 - p1
        for k in range(per):
            t = k / per
            out.append(0.5 * (
                2 * p1 + (p2 - p0) * t + (2 * p0 - 5 * p1 + 4 * p2 - p3) * t * t
                + (3 * p1 - p0 - 3 * p2 + p3) * t * t * t
            ))
    if not cyclic:
        out.append(pts[-1])
    return out


def tubes(name, paths, radius, mat=None, cyclic=False, taper=None, sides=3, scales=None):
    """One object of round tubes along `paths` (lists of points).
    `taper(t)` scales the radius along each path, t running 0..1;
    `scales` gives each path a thickness of its own."""
    curve = bpy.data.curves.new(name, "CURVE")
    curve.dimensions = "3D"
    curve.bevel_depth = radius
    curve.bevel_resolution = sides
    curve.use_fill_caps = True
    for index, path in enumerate(paths):
        spline = curve.splines.new("POLY")
        spline.points.add(len(path) - 1)
        last = max(1, len(path) - 1)
        thickness = scales[index] if scales is not None else 1.0
        for i, (point, p) in enumerate(zip(spline.points, path)):
            point.co = (p[0], p[1], p[2], 1.0)
            point.radius = thickness * (taper(i / last) if taper is not None else 1.0)
        spline.use_cyclic_u = cyclic
    if mat is not None:
        curve.materials.append(mat)
    return link(bpy.data.objects.new(name, curve))


def outline_prism(name, outline, height, mats=(), bevel=0.0, smooth=False):
    """An object: the flat shape `outline` ([(x, y), ...], anticlockwise)
    given `height`, resting on z = 0, optionally with rounded edges."""
    n = len(outline)
    verts = [(x, y, 0.0) for x, y in outline] + [(x, y, height) for x, y in outline]
    faces = [tuple(reversed(range(n))), tuple(range(n, 2 * n))]
    faces += [(i, (i + 1) % n, n + (i + 1) % n, n + i) for i in range(n)]
    obj = mesh_object(name, verts, faces, mats, smooth=smooth)
    if bevel > 0.0:
        mod = obj.modifiers.new("Bevel", "BEVEL")
        mod.width = bevel
        mod.segments = 4
        mod.limit_method = "ANGLE"
    return obj


def star_outline(points, outer, inner, turn=0.0):
    return [
        ((outer if i % 2 == 0 else inner) * math.cos(turn + math.pi * i / points),
         (outer if i % 2 == 0 else inner) * math.sin(turn + math.pi * i / points))
        for i in range(points * 2)
    ]


def heart_outline(count=96, size=1.0):
    """The classic heart curve, anticlockwise, about one unit tall, centred
    a little below its notch."""
    out = []
    for i in range(count):
        t = TAU * i / count
        x = 16.0 * math.sin(t) ** 3
        y = 13.0 * math.cos(t) - 5.0 * math.cos(2 * t) - 2.0 * math.cos(3 * t) - math.cos(4 * t)
        out.append((-x * size / 30.0, (y + 2.5) * size / 30.0))
    return out


# --- Things many scenes share ---------------------------------------------------

def backdrop(stops, y=24.0, half=(46.0, 26.0), lo=None, hi=None, strength=1.0, lights_scene=True):
    """A painted wall behind a scene shot along +Y: light whose colour runs
    bottom to top through `stops`."""
    lo = -half[1] if lo is None else lo
    hi = half[1] if hi is None else hi
    mat = glow_gradient("Backdrop", stops, "Z", lo, hi, strength)
    w, h = half
    obj = mesh_object("Backdrop", [(-w, 0, -h), (w, 0, -h), (w, 0, h), (-w, 0, h)], [(0, 1, 2, 3)], mat, smooth=False)
    obj.location = (0.0, y, 0.0)
    obj.visible_shadow = False
    if not lights_scene:
        obj.visible_diffuse = False
        obj.visible_glossy = False
    return obj


def sprite(location, radius, color, strength=1.0, alpha=0.3, power=2.0, toward=(0.0, -1.0, 0.0)):
    """A soft round glow: a disc of light facing `toward`."""
    mat = halo("Halo", color, strength, alpha, power)
    obj = mesh_object("Halo", [(-1, -1, 0), (1, -1, 0), (1, 1, 0), (-1, 1, 0)], [(0, 1, 2, 3)], mat, smooth=False)
    obj.location = location
    obj.scale = (radius, radius, radius)
    obj.rotation_mode = "QUATERNION"
    obj.rotation_quaternion = Vector(toward).to_track_quat("Z", "Y")
    obj.visible_shadow = False
    return obj


def ray(top, angle, length, width, color="#ffffff", alpha=0.15, strength=1.0):
    """A shaft of light from `top`, hanging down at `angle` (radians from
    vertical), for scenes shot along +Y. Faint at its edges and where it
    ends, so many can overlap."""
    mat = glow("Ray", color, strength)
    tree = mat.node_tree
    # In object space the shaft is x in -1..1 at its foot, z from 0 to -1.
    along = math_node(tree, "MULTIPLY", coordinate(tree, "Z"), -1.0)
    half = math_node(tree, "ADD", math_node(tree, "MULTIPLY", along, 0.78), 0.22)
    across = math_node(tree, "DIVIDE", math_node(tree, "ABSOLUTE", coordinate(tree, "X")), half)
    edge = math_node(tree, "POWER", remap(tree, across, 0.0, 1.0, 1.0, 0.0), 1.6)
    tail = math_node(tree, "POWER", remap(tree, along, 0.0, 1.0, 1.0, 0.0), 1.3)
    head = remap(tree, along, 0.0, 0.06)
    shaped = math_node(tree, "MULTIPLY", math_node(tree, "MULTIPLY", edge, tail), head)
    emission = next(n for n in tree.nodes if n.type == "EMISSION")
    see_through(tree, emission.outputs[0], math_node(tree, "MULTIPLY", shaped, alpha))
    obj = mesh_object("Ray", [(-0.22, 0, 0), (0.22, 0, 0), (1, 0, -1), (-1, 0, -1)], [(0, 1, 2, 3)], mat, smooth=False)
    obj.location = top
    obj.scale = (width, 1.0, length)
    obj.rotation_euler = (0.0, angle, 0.0)
    obj.visible_shadow = False
    obj.visible_diffuse = False
    return obj


def specks(count, box, radius, color, strength=1.5, seed=1):
    """Tiny lights scattered through `box` ((x0, x1), (y0, y1), (z0, z1)):
    plankton, dust, far stars. Out of focus they turn into soft discs."""
    rng = random.Random(seed)
    # (Round enough that the sharp ones do not show their facets.)
    data = ball_data("Speck", 2, glow("Speck", color, strength))
    for _ in range(count):
        location = tuple(rng.uniform(lo, hi) for lo, hi in box)
        obj = instance(data, location, scale=rng.uniform(*radius))
        obj.visible_shadow = False
    return data
