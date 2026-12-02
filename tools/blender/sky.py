"""What is overhead, for Heartkelp's backgrounds: clouds you can see into,
a sky full of stars, and worlds to hang in it.

Clouds are real volumes: a density worked out here with numpy, written to
an OpenVDB file in Blender's temporary folder and rendered as fog. Stars
are a picture painted with numpy and shown behind everything else.
"""

import math
import os

import bpy
import numpy as np

from kit import blur, color_ramp, coordinate, link, material, math_node, mix_color, principled, remap, rgba, see_through, tree_of


# --- Noise ------------------------------------------------------------------
# Blocks of noise, `size` voxels each way, that repeat without a seam, so
# a cloud of any size can read them at any scale (see `sampled`).

def rolling(seed, size=128, octaves=((4, 1.0), (8, 0.5), (16, 0.25), (32, 0.125))):
    """Smooth hills and hollows at every size (gradient noise, summed over
    octaves), about -1..1: what makes one part of a cloud unlike another."""
    rng = np.random.default_rng(seed)
    total = np.zeros((size, size, size), dtype=np.float32)
    for cells, weight in octaves:
        slopes = rng.normal(size=(cells, cells, cells, 3)).astype(np.float32)
        slopes /= np.linalg.norm(slopes, axis=-1, keepdims=True)
        at = (np.arange(size, dtype=np.float32) + 0.5) * cells / size
        cell, f = np.floor(at).astype(np.int64), at - np.floor(at)
        ease = f * f * f * (f * (f * 6.0 - 15.0) + 10.0)
        value = np.zeros((size, size, size), dtype=np.float32)
        for dx in (0, 1):
            for dy in (0, 1):
                for dz in (0, 1):
                    g = slopes[(cell + dx) % cells][:, (cell + dy) % cells][:, :, (cell + dz) % cells]
                    dot = g[..., 0] * (f - dx)[:, None, None] + g[..., 1] * (f - dy)[None, :, None] + g[..., 2] * (f - dz)[None, None, :]
                    share = ((ease if dx else 1.0 - ease)[:, None, None] * (ease if dy else 1.0 - ease)[None, :, None]
                             * (ease if dz else 1.0 - ease)[None, None, :])
                    value += dot * share
        total += weight * value
    return np.clip(total / total.std() * 0.4, -1.0, 1.0)


def billows(seed, size=128, octaves=((4, 0.62), (8, 0.28), (16, 0.10)), round_off=10.0):
    """Round lumps packed together, 1 in the middle of a lump and falling
    to the creases between (Worley noise, turned over). On its own this
    is the shape of foam; on top of `rolling` hills it is the bulges of a
    cloud and the tufts its thin edge breaks into.

    Two lumps of plain Worley noise meet in a sharp V along a flat wall,
    and a cloud made of them has straight-sided cracks in it. Here they
    run into one another instead (a soft minimum of the distances, not
    the least of them), more gently for a smaller `round_off`.
    """
    rng = np.random.default_rng(seed)
    total = np.zeros((size, size, size), dtype=np.float32)
    for cells, weight in octaves:
        points = rng.random((cells, cells, cells, 3), dtype=np.float32)
        at = (np.arange(size, dtype=np.float32) + 0.5) * cells / size
        cell, inside = np.floor(at).astype(np.int64), at - np.floor(at)
        near = np.zeros((size, size, size), dtype=np.float32)
        for dx in (-1, 0, 1):
            for dy in (-1, 0, 1):
                for dz in (-1, 0, 1):
                    p = points[(cell + dx) % cells][:, (cell + dy) % cells][:, :, (cell + dz) % cells]
                    d = ((dx + p[..., 0] - inside[:, None, None]) ** 2 + (dy + p[..., 1] - inside[None, :, None]) ** 2
                         + (dz + p[..., 2] - inside[None, None, :]) ** 2)
                    near += np.exp(-round_off * np.sqrt(d))
        total += weight * (1.0 - np.clip(-np.log(near) / round_off, 0.0, 1.0))
    return total


def whirls(seed, size=128):
    """A wind that goes round and round and nowhere else, as three blocks
    (its x, y and z, each about -1..1): the curl of three blocks of
    hills, so that it neither squeezes what it carries nor pulls it
    apart."""
    a, b, c = (rolling(seed + k, size, ((3, 1.0), (6, 0.5), (12, 0.25))) for k in range(3))

    def slope(block, axis):
        return (np.roll(block, -1, axis=axis) - np.roll(block, 1, axis=axis)) * (size / 2.0)

    wind = [slope(c, 1) - slope(b, 2), slope(a, 2) - slope(c, 0), slope(b, 0) - slope(a, 1)]
    scale = 1.0 / (2.0 * np.sqrt(sum(part * part for part in wind)).mean())
    return [np.clip(part * scale, -1.0, 1.0).astype(np.float32) for part in wind]


def cloud_noise(seed=3):
    """The blocks a cloud is made from: hills, lumps, and a wind to pull
    its edges about."""
    return rolling(seed), billows(seed + 2), whirls(seed + 4)


def sampled(block, x, y, z, period, shift=(0.0, 0.0, 0.0)):
    """Read the repeating `block` on the grid of points x by y by z (three
    lists of coordinates), one repeat every `period` units, smoothly
    between its voxels."""
    n = block.shape[0]
    out = block
    for axis, (values, offset) in enumerate(zip((x, y, z), shift)):
        at = (np.asarray(values, dtype=np.float64) + offset) * (n / period)
        low = np.floor(at)
        part = (at - low).astype(np.float32)
        low = low.astype(np.int64) % n
        shape = [1, 1, 1]
        shape[axis] = -1
        part = part.reshape(shape)
        out = np.take(out, low, axis=axis) * (1.0 - part) + np.take(out, (low + 1) % n, axis=axis) * part
    return out


def probe(block, x, y, z):
    """Read the repeating `block` (one repeat a unit) at any points at all:
    x, y and z are arrays of one shape. Smooth between voxels. (`sampled`
    is for a grid of points, and far cheaper there.)"""
    n = block.shape[0]
    flat = block.reshape(-1)
    out = np.empty(x.shape, dtype=np.float32)
    rows = max(1, (1 << 21) // max(1, x[0].size))
    for start in range(0, x.shape[0], rows):
        cut = slice(start, start + rows)
        index, part = [], []
        for values in (x[cut], y[cut], z[cut]):
            at = values * n
            low = np.floor(at)
            part.append((at - low).astype(np.float32))
            index.append(low.astype(np.int64) % n)
        total = 0.0
        for dx in (0, 1):
            ix = ((index[0] + dx) % n) * (n * n)
            wx = part[0] if dx else 1.0 - part[0]
            for dy in (0, 1):
                iy = ix + ((index[1] + dy) % n) * n
                wy = wx * (part[1] if dy else 1.0 - part[1])
                for dz in (0, 1):
                    total = total + flat[iy + (index[2] + dz) % n] * (wy * (part[2] if dz else 1.0 - part[2]))
        out[cut] = total
    return out


# --- Clouds -----------------------------------------------------------------

def _clouded(inside, axes, noise, scale, shift, level, soft=1.0, fray=0.75):
    """Turn "how far inside the smooth shape" into a cloud's density, in
    place. `scale` is the size of the cloud's large bulges; `level` is 0
    at a flat base and 1 well above it (an array, or 1.0).

    What makes it a cloud and not a dollop of foam. Its surface heaves
    at the size of the whole cloud first, and that is the largest
    movement in it; bulges a third of that size ride on the swells, and
    smaller ones on those, each less than the last. The bulges are not
    everywhere: they crowd where a swell is rising, and its hollows are
    left smooth. And it has no skin: the density climbs slowly from
    nothing over a broad outer shell, crisp where the cloud is boiling
    up and loose elsewhere, and in that shell it comes and goes in
    tufts.
    """
    hills, lumps = noise[0], noise[1]
    swell = sampled(hills, *axes, 5.6 * scale, shift)
    boil = np.clip(0.55 + 1.2 * swell, 0.12, 1.0)
    heave = 0.62 * swell + 0.20 * sampled(hills, *axes, 2.1 * scale, shift[::-1])
    del swell
    heave += boil * (0.44 * (sampled(lumps, *axes, 3.0 * scale, shift) - 0.45) + 0.15 * (sampled(lumps, *axes, 1.1 * scale, shift[::-1]) - 0.45))
    inside += heave * scale * (0.35 + 0.65 * level)
    del heave
    loose = np.clip(0.5 - 1.4 * sampled(hills, *axes, 3.3 * scale, (shift[1], shift[2], shift[0])), 0.0, 1.0)
    loose = np.maximum(loose, 1.0 - boil)
    del boil
    inside /= soft * scale * (0.08 + 0.50 * loose + 0.45 * (1.0 - level))
    del loose
    np.clip(inside, 0.0, 1.0, out=inside)
    inside *= inside * (3.0 - 2.0 * inside)
    np.power(inside, 1.5, out=inside)
    inside *= np.clip(1.15 - fray * (1.0 - sampled(lumps, *axes, 0.9 * scale, (shift[2], shift[0], shift[1]))) * (1.0 - inside), 0.0, 1.0)
    return inside


def _wisped(density, axes, noise, scale, shift, reach=0.30):
    """Pull a cloud's density about with a wind that goes in whirls
    (large ones, then small ones on top), `reach` times `scale` at most:
    lumps are drawn out into hooks and tails, and thin edges into wisps,
    as real ones are by the air they rise through. Returns a new block."""
    from concurrent.futures import ThreadPoolExecutor
    wind = noise[2]
    voxel = float(axes[0][1] - axes[0][0])
    shape = density.shape
    flat = density.reshape(-1)
    out = np.empty_like(density)

    def carried(rows):
        cut = (axes[0][rows], axes[1], axes[2])
        at = []
        for k in range(3):
            push = (reach * scale * sampled(wind[k], *cut, 4.2 * scale, shift) + 0.33 * reach * scale * sampled(wind[(k + 1) % 3], *cut, 1.3 * scale, shift[::-1])) / voxel
            grid = np.arange(shape[k], dtype=np.float32)
            grid = grid[rows] if k == 0 else grid
            lift = [1, 1, 1]
            lift[k] = -1
            at.append(np.clip(grid.reshape(lift) + push, 0.0, shape[k] - 1.001))
        low = [np.floor(a).astype(np.int64) for a in at]
        part = [(a - l).astype(np.float32) for a, l in zip(at, low)]
        del at
        total = 0.0
        for dx in (0, 1):
            ix = (low[0] + dx) * (shape[1] * shape[2])
            wx = part[0] if dx else 1.0 - part[0]
            for dy in (0, 1):
                iy = ix + (low[1] + dy) * shape[2]
                wy = wx * (part[1] if dy else 1.0 - part[1])
                for dz in (0, 1):
                    total = total + flat[iy + low[2] + dz] * (wy * (part[2] if dz else 1.0 - part[2]))
        out[rows] = total

    step = max(1, (1 << 21) // (shape[1] * shape[2]))
    with ThreadPoolExecutor(8) as pool:
        list(pool.map(carried, [slice(a, min(shape[0], a + step)) for a in range(0, shape[0], step)]))
    return out


def cumulus(noise, seed, width=6.0, voxel=0.03, heap=1.0, soft=1.0):
    """The density of one cumulus cloud, as a block of voxels, and the
    position of the block's corner. The cloud's flat base sits on z = 0 and
    is centred on x = y = 0.

    A few broad heaps run together into one mass (a smooth union), with
    towers standing on them, taller with `heap`; cut flat underneath the
    way rising air leaves it; and then given a cloud's surface (see
    `_clouded`). `soft` blurs its edge.
    """
    rng = np.random.default_rng(seed)
    r0 = 0.21 * width
    puffs = []
    count = int(rng.integers(3, 6))
    for i in range(count):
        t = (i + 0.5) / count * 2.0 - 1.0
        r = r0 * (1.0 - 0.45 * abs(t) ** 1.5) * rng.uniform(0.9, 1.2)
        puffs.append((0.34 * width * t + rng.uniform(-0.04, 0.04) * width, rng.uniform(-0.07, 0.07) * width, 0.6 * r, r))
    # Towers: heaps on the heaps, each smaller and higher, several of
    # them side by side and no two the same height, so the cloud has the
    # outline of a range of hills and not of a post.
    for _ in range(int(rng.integers(3, 6))):
        x, y, z, r = rng.uniform(-0.3, 0.3) * width, rng.uniform(-0.07, 0.07) * width, r0 * 0.8, r0 * rng.uniform(0.75, 1.0)
        for _ in range(max(1, int(round(heap * rng.uniform(0.6, 2.4))))):
            puffs.append((x, y, z, r))
            x, y, z, r = x + rng.uniform(-0.45, 0.45) * r, y + rng.uniform(-0.2, 0.2) * r, z + r * rng.uniform(0.6, 0.9), r * rng.uniform(0.76, 0.92)

    reach, blend = 0.95 * r0, 0.55 * r0
    lo = np.array([min(p[0] - p[3] for p in puffs) - reach, min(p[1] - p[3] for p in puffs) - reach, -0.4 * reach])
    hi = np.array([max(p[i] + p[3] for p in puffs) + reach for i in range(3)])
    shape = np.ceil((hi - lo) / voxel).astype(int)
    axes = [(lo[i] + (np.arange(shape[i], dtype=np.float32) + 0.5) * voxel) for i in range(3)]

    # How far inside the cloud each voxel is (negative outside). Each heap
    # only has a say in its own neighbourhood.
    inside = np.full(tuple(shape), -9.0, dtype=np.float32)
    for cx, cy, cz, r in puffs:
        near = r + reach + blend
        cut = tuple(slice(max(0, int((c - near - lo[i]) / voxel)), min(int(shape[i]), int((c + near - lo[i]) / voxel) + 1))
                    for i, c in enumerate((cx, cy, cz)))
        x, y, z = (axes[0][cut[0]][:, None, None], axes[1][cut[1]][None, :, None], axes[2][cut[2]][None, None, :])
        d = r - np.sqrt((x - cx) ** 2 + (y - cy) ** 2 + ((z - cz) * 1.08) ** 2)
        part = inside[cut]
        h = np.maximum(blend - np.abs(part - d), 0.0) / blend
        inside[cut] = np.maximum(part, d) + h * h * (blend * 0.25)
    z = axes[2][None, None, :]
    level = np.clip(z / (0.4 * r0), 0.0, 1.0)
    level = level * level * (3.0 - 2.0 * level)
    np.minimum(inside, z * 1.6 + 0.02 * r0, out=inside)
    shift = tuple(rng.uniform(0.0, 50.0, 3))
    return _wisped(_clouded(inside, axes, noise, 0.36 * r0, shift, level, soft), axes, noise, 0.36 * r0, shift), lo


def fog_object(name, density, corner, voxel, mat, at=(0.0, 0.0, 0.0)):
    """A Blender volume object holding `density`: a block of voxels whose
    first corner is `corner` away from `at`."""
    import openvdb
    grid = openvdb.FloatGrid()
    # (It reads the block as one run of memory: a slice of a larger block
    # has to be copied out first, or the cloud comes out in stripes.)
    # Nearly nothing is nothing: the fringes fade off through values too
    # small to see, and leaving them in keeps the renderer busy with
    # empty air.
    grid.copyFromArray(np.ascontiguousarray(density, dtype=np.float32), tolerance=0.004)
    grid.name = "density"
    grid.transform = openvdb.createLinearTransform(voxelSize=voxel)
    path = os.path.join(bpy.app.tempdir, f"{name}.vdb")
    openvdb.write(path, grids=[grid])
    volume = bpy.data.volumes.new(name)
    volume.filepath = path
    volume.materials.append(mat)
    obj = link(bpy.data.objects.new(name, volume))
    # (A voxel's value belongs to its middle.)
    obj.location = tuple(float(a + c + 0.5 * voxel) for a, c in zip(at, corner))
    return obj


def cloud_material(name, density=16.0, color=(1.0, 1.0, 1.0), forward=0.6, haze=None, veil=0.0, far=None):
    """What a cloud is made of: droplets that scatter all the light that
    reaches them, mostly onwards. With `haze`, the cloud also gives off a
    little light of that colour, the way the air in front of a far-off
    cloud does; with `far` = (from, to), none at the first distance from
    the camera and all of `veil` at the second."""
    mat = bpy.data.materials.new(name)
    tree = tree_of(mat)
    tree.nodes.clear()
    fog = tree.nodes.new("ShaderNodeVolumePrincipled")
    fog.inputs["Color"].default_value = (*color, 1.0)
    fog.inputs["Density"].default_value = density
    fog.inputs["Anisotropy"].default_value = forward
    if haze is not None:
        # (Only where there is cloud: an emission that is not tied to the
        # density lights up the whole box the cloud came in.)
        info = tree.nodes.new("ShaderNodeVolumeInfo")
        amount = math_node(tree, "MULTIPLY", info.outputs["Density"], veil)
        if far is not None:
            view = tree.nodes.new("ShaderNodeCameraData")
            amount = math_node(tree, "MULTIPLY", amount, remap(tree, view.outputs["View Distance"], far[0], far[1]))
        fog.inputs["Emission Color"].default_value = (*haze, 1.0)
        tree.links.new(amount, fog.inputs["Emission Strength"])
    out = tree.nodes.new("ShaderNodeOutputMaterial")
    tree.links.new(fog.outputs[0], out.inputs["Volume"])
    return mat


def sea_of_cloud(noise, x, y, z, top, floor, relief=2.2, scale=2.6, soft=1.5, sinks=None):
    """The density of a sea of cloud seen from above, at the points of the
    grid x by y by z (three evenly spaced lists of places in the scene):
    one layer, its top a rolling country round the height `top`, with
    the same surface a cumulus has, thinning away to nothing at `floor`
    (nobody sees its underside). It depends only on where a point is, so
    blocks worked out separately, at whatever fineness, join without a
    seam.

    `sinks` is (from y, to y, how far): the sea falls away by that much
    between the two, and lies flatter there, so that the end of it
    nearest the camera is under the bottom of the picture and not
    standing in front of it like a wall.
    """
    voxel = float(x[1] - x[0])
    # (Worked out a little way past each side, so that what the wind
    # carries in over the edge is there to be carried.)
    spare = int(math.ceil(0.27 * scale / voxel))
    past = voxel * np.arange(1, spare + 1, dtype=np.float32)
    axes = [np.concatenate([a[0] - past[::-1], a, a[-1] + past]).astype(np.float32) for a in (x, y)] + [np.asarray(z, dtype=np.float32)]
    hills = noise[0]
    crest = relief * (1.1 * sampled(hills, axes[0], axes[1], [3.7], 46.0) + 0.6 * sampled(hills, axes[0], axes[1], [9.1], 17.0))
    if sinks is not None:
        sunk = np.clip((axes[1] - sinks[0]) / (sinks[1] - sinks[0]), 0.0, 1.0)
        sunk = (sunk * sunk * (3.0 - 2.0 * sunk))[None, :, None]
        crest = crest * (1.0 - 0.6 * sunk) - sinks[2] * sunk
    inside = (top + crest - axes[2][None, None, :]).astype(np.float32)
    shift = (11.0, 23.0, 5.0)
    # (Pulled about less than a cumulus is: a long reach folds the creases
    # of so broad a surface into deep slots.)
    density = _wisped(_clouded(inside, axes, noise, scale, shift, 1.0, soft, fray=0.5), axes, noise, scale, shift, reach=0.18)[spare:-spare, spare:-spare]
    density *= np.clip((axes[2] - floor) / 2.0, 0.0, 1.0)[None, None, :]
    return density


def _emptied(density, axes, holes):
    """Leave nothing of `density` (given at the points of the grid `axes`)
    inside each of `holes`: blocks of space, ((x0, x1), (y0, y1), (z0,
    z1)), each taken from its z0 upwards."""
    for hole in holes:
        density[tuple(slice(int(np.searchsorted(axis, low)), int(np.searchsorted(axis, high)) if k < 2 else None)
                      for k, (axis, (low, high)) in enumerate(zip(axes, hole)))] = 0.0


def cloud_bank(noise, name, mat, across, voxel, floor, ceiling, holes=(), **sea):
    """One sheet of a sea of cloud (see `sea_of_cloud`, which takes the
    rest of the arguments): what of it lies in `across` ((x0, x1), (y0,
    y1)) between `floor` and `ceiling`. The sea can be laid in several
    sheets, coarser (a larger `voxel`) the further off they are.

    `holes` are blocks of space to leave empty: where a cumulus stands in
    the sea, the cumulus brings its own piece of sea with it (see
    `cloud`), so that the two are one body of cloud and not two bodies
    passing through each other. (Two fog objects in one place are also
    more than the renderer can be trusted with: where both gave off
    light it left a white-hot spot.)
    """
    axes = [np.arange(low + voxel / 2.0, high, voxel, dtype=np.float32) for low, high in (*across, (floor, ceiling))]
    density = sea_of_cloud(noise, *axes, floor=floor, **sea)
    _emptied(density, axes, holes)
    return fog_object(name, density, [across[0][0], across[1][0], floor], voxel, mat)


def cloud(noise, name, at, width, seed, mat, across=260, sea=None, holes=(), **shape):
    """One cumulus with the middle of its base at `at`, `width` wide,
    modelled `across` voxels wide. (A voxel much bigger than a pixel and
    a half shows: the cloud goes soft, like one out of focus.)

    With `sea` (the arguments of `sea_of_cloud`, and its `ceiling`), the
    cumulus stands in that sea, and its block holds the sea round its
    foot as well, as finely modelled as itself, except in `holes` (the
    blocks of the clouds made before it). Returns the block of space it
    fills, for later clouds and the sea's own sheets to leave empty.
    """
    voxel = width / across
    density, corner = cumulus(noise, seed, width, voxel, **shape)
    low = [a + c for a, c in zip(at, corner)]
    if sea is not None:
        sea = dict(sea)
        axes = [low[k] + (np.arange(density.shape[k], dtype=np.float32) + 0.5) * voxel for k in range(3)]
        under = int(np.searchsorted(axes[2], sea.pop("ceiling")))
        if under > 0:
            axes[2] = axes[2][:under]
            foot = sea_of_cloud(noise, *axes, **sea)
            _emptied(foot, axes, holes)
            np.maximum(density[:, :, :under], foot, out=density[:, :, :under])
    fog_object(name, density, corner, voxel, mat, at)
    return [(low[k], low[k] + density.shape[k] * voxel) for k in range(3)]


# --- Stars ------------------------------------------------------------------

def fbm(x, y, seed=0, octaves=5, gain=0.5):
    """Cloudy noise at the points (x, y), about 0..1 and 0.5 on average:
    smooth hills (gradient noise) summed over `octaves` scales, each
    half the size of the last and `gain` times as strong."""
    rng = np.random.default_rng(seed)
    order = rng.permutation(256)
    angle = rng.random(256) * 2.0 * math.pi
    slope_x, slope_y = np.cos(angle).astype(np.float32), np.sin(angle).astype(np.float32)
    x, y = np.asarray(x, dtype=np.float32), np.asarray(y, dtype=np.float32)
    total, weight, norm = 0.0, 1.0, 0.0
    for _ in range(octaves):
        xi, yi = np.floor(x).astype(np.int64), np.floor(y).astype(np.int64)
        fx, fy = x - xi, y - yi
        ex, ey = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0), fy * fy * fy * (fy * (fy * 6.0 - 15.0) + 10.0)
        value = 0.0
        for dx in (0, 1):
            column = order[(xi + dx) & 255]
            for dy in (0, 1):
                corner = order[(column + yi + dy) & 255]
                value = value + (slope_x[corner] * (fx - dx) + slope_y[corner] * (fy - dy)) * ((ex if dx else 1.0 - ex) * (ey if dy else 1.0 - ey))
        total = total + weight * value
        norm += weight
        weight *= gain
        # (Turned a little each time, so the lattices do not line up.)
        x, y = 1.62 * x + 1.18 * y + 17.3, -1.18 * x + 1.62 * y + 5.1
    return 0.5 + 0.85 * total / norm


def galaxy(size, seed=3, arms=2, wind=2.4):
    """A spiral galaxy seen face on, as a picture `size` pixels square
    (linear light): a yellow heart and a bar of old stars, arms of young
    blue ones winding out of the bar's ends, brighter in places, with a
    lane of dust inside each and a little pink where stars are being
    born. From this far off no star in it shows: its light comes in
    clouds. (Broken up into specks it was grit.)"""
    y, x = np.meshgrid(np.linspace(-1.0, 1.0, size, dtype=np.float32), np.linspace(-1.0, 1.0, size, dtype=np.float32), indexing="ij")
    r = np.sqrt(x * x + y * y) + 1e-5
    # (Unwound: along an arm this stays the same.)
    phase = np.arctan2(y, x) - wind * np.log(r / 0.07) + 1.6 * (fbm(x * 3.0 + 3.0, y * 3.0, seed, 3) - 0.5)
    arm = (0.5 + 0.5 * np.cos(arms * phase)) ** 2.5 * np.clip((r - 0.08) / 0.14, 0.0, 1.0)
    cloudy = 0.55 + 0.9 * fbm(x * 7.0, y * 7.0 + 9.0, seed + 1, 3)
    disc = np.exp(-r / 0.27)
    young = disc * (0.16 + 1.15 * arm * cloudy) * np.clip((0.98 - r) / 0.45, 0.0, 1.0) ** 1.5
    bar = np.exp(-((x * math.cos(0.6) + y * math.sin(0.6)) / 0.20) ** 2 - ((-x * math.sin(0.6) + y * math.cos(0.6)) / 0.07) ** 2)
    old = np.exp(-(r / 0.085) ** 1.1) + 0.45 * bar + 0.10 * np.exp(-r / 0.16)
    # Dust rides the inner edge of each arm.
    lane = (0.5 + 0.5 * np.cos(arms * phase + 1.1)) ** 4.0 * np.clip((r - 0.06) / 0.1, 0.0, 1.0) * np.clip((0.8 - r) / 0.4, 0.0, 1.0)
    clear = np.exp(-(1.5 * lane * cloudy)[..., None] * np.array([0.8, 1.0, 1.25], dtype=np.float32))
    picture = (young[..., None] * np.array([0.62, 0.76, 1.0], dtype=np.float32) + 0.9 * old[..., None] * np.array([1.0, 0.85, 0.62], dtype=np.float32)) * clear
    born = np.clip((fbm(x * 11.0, y * 11.0, seed + 2, 2) - 0.60) / 0.14, 0.0, 1.0) * arm * disc
    picture += (0.5 * born)[..., None] * np.array([1.0, 0.45, 0.55], dtype=np.float32)
    return blur(picture.astype(np.float32), size / 160.0)


def tilted(picture, out_size, slant, lean):
    """`picture` (square, face on) as seen at a slant (degrees from face
    on) and turned by `lean` degrees, on a canvas `out_size` square."""
    n = picture.shape[0]
    y, x = np.meshgrid(np.linspace(-1.0, 1.0, out_size, dtype=np.float32), np.linspace(-1.0, 1.0, out_size, dtype=np.float32), indexing="ij")
    c, s = math.cos(math.radians(lean)), math.sin(math.radians(lean))
    px, py = x * c + y * s, (-x * s + y * c) / math.cos(math.radians(slant))
    fx, fy = (px * 0.5 + 0.5) * (n - 1), (py * 0.5 + 0.5) * (n - 1)
    inside = (fx >= 0) & (fx <= n - 1.001) & (fy >= 0) & (fy <= n - 1.001)
    fx, fy = np.clip(fx, 0, n - 1.001), np.clip(fy, 0, n - 1.001)
    x0, y0 = fx.astype(int), fy.astype(int)
    ax, ay = (fx - x0)[..., None], (fy - y0)[..., None]
    out = (picture[y0, x0] * (1 - ax) + picture[y0, x0 + 1] * ax) * (1 - ay) + (picture[y0 + 1, x0] * (1 - ax) + picture[y0 + 1, x0 + 1] * ax) * ay
    return out * inside[..., None]


def starfield(width, height, seed=7, band=-27.0, centre=-0.9, spiral=(0.655, 0.80)):
    """A night sky far from any lamp, as a picture (height x width x 3,
    rows from the bottom, linear light) to put behind a scene.

    Across it the Milky Way as you see it from inside: a band of light at
    `band` degrees, swelling and turning gold towards the galaxy's heart
    (`centre`, how far along the band from the middle of the picture),
    blue-white away from it; clotted into star clouds; and split along
    its length by lanes of dust that branch and fray, brown at their
    thin edges where the starlight comes through reddened. Then the stars
    themselves, crowding into the band, a few bright and many faint; a
    few small nebulae; and another galaxy or two, a long way off, the
    nearest of them at `spiral` (across and up, as parts of the picture).

    All of it is soft: the band is light from stars too far off to see
    one by one, and mottled, hard-edged or peppered with stars it reads
    as a rough picture, not as a far one.
    """
    rng = np.random.default_rng(seed)
    aspect = width / height
    v, u = np.meshgrid(np.linspace(-1.0, 1.0, height, dtype=np.float32), np.linspace(-aspect, aspect, width, dtype=np.float32), indexing="ij")
    turn = math.radians(band)
    along = u * math.cos(turn) + v * math.sin(turn)
    across = -u * math.sin(turn) + v * math.cos(turn) + 0.045 * along * along - 0.05
    # The band wanders, and everything in it wanders with it.
    warp_a = fbm(along * 0.9 + 4.0, across * 1.4, seed + 1, 4) - 0.5
    warp_b = fbm(along * 2.6 + 9.0, across * 3.4 + 2.0, seed + 2, 4) - 0.5
    d = across + 0.16 * warp_a + 0.05 * warp_b
    s = along - centre
    heart = np.exp(-(s / 0.50) ** 2 - (d / 0.24) ** 2)
    reach = 0.30 + 0.70 * np.exp(-(s / 1.5) ** 2)
    disc = (0.80 * np.exp(-np.abs(d) / 0.105) + 0.16 * np.exp(-(d / 0.30) ** 2)) * reach
    # Star clouds: the light comes in clots, drawn out along the band.
    clots = fbm(along * 2.2 + 0.6 * warp_a, d * 6.0, seed + 3, 6, 0.55)
    small = fbm(along * 9.0, d * 16.0 + 3.0, seed + 4, 5, 0.6)
    light = (disc + 1.5 * heart) * (0.42 + 1.40 * clots ** 1.55) * (0.86 + 0.28 * small)

    # Dust. One great rift down the middle of the band: clouds of it,
    # billowing, thick in the middle and ragged at the edges; thinner
    # lanes beside it; and a few strands that leave the band altogether.
    billow = 0.65 * fbm(along * 1.5 + 1.1 * warp_a + 5.0, d * 4.2 + 0.9 * warp_b, seed + 5, 6, 0.55) + 0.35 * fbm(along * 3.4 + 2.0, d * 7.5 + 1.4 * warp_b, seed + 12, 5, 0.55)
    ragged = fbm(along * 5.5 + 1.0, d * 12.0 + 4.0, seed + 6, 5, 0.6)
    pinch = 0.45 + 1.1 * fbm(along * 0.8 + 11.0, d * 0.5, seed + 7, 3)
    sway = 0.07 * (fbm(along * 0.7 + 31.0, d * 0.3, seed + 13, 3) - 0.5)
    hug = np.exp(-((d + 0.012 + sway) / (0.095 * pinch)) ** 2)
    rift = np.clip((billow + 0.18 * (ragged - 0.5) - 0.455) / 0.23, 0.0, 1.0) * hug
    side = np.clip((fbm(along * 2.6 + 0.8 * warp_a + 9.0, d * 8.0 + 2.0, seed + 8, 6, 0.55) + 0.15 * (ragged - 0.5) - 0.53) / 0.21, 0.0, 1.0) * np.exp(-((d + sway) / 0.19) ** 2)
    strand = 1.0 - np.abs(2.0 * fbm(along * 1.3 + 1.6 * warp_a + 21.0, d * 3.0 + 1.2 * warp_b, seed + 9, 5, 0.5) - 1.0)
    strand = np.clip((strand - 0.78) / 0.16, 0.0, 1.0) * np.exp(-(d / 0.45) ** 2) * np.clip((fbm(u * 0.9 + 1.0, v * 0.9, seed + 10, 3) - 0.42) / 0.2, 0.0, 1.0)
    # (Its edges are soft: dust is a cloud, and a hard edge on it reads
    # as a stain on the picture.)
    dust = blur((3.4 * rift * rift * (3.0 - 2.0 * rift) + 1.7 * side + 0.9 * strand)[..., None], 1.6 * width / 1920.0)[..., 0]
    # Dust takes the blue out first: light that has come through it is browner.
    clear = np.exp(-dust[..., None] * np.array([0.62, 1.0, 1.42], dtype=np.float32))
    gold = np.clip(heart * 1.3 + 0.22 * np.exp(-(s / 1.2) ** 2), 0.0, 1.0)[..., None]
    tint = (1.0 - gold) * np.array([0.48, 0.70, 1.0], dtype=np.float32) + gold * np.array([1.0, 0.77, 0.46], dtype=np.float32)
    sky = 0.14 * light[..., None] * tint * clear
    # The dark between: never quite black, and never quite even.
    deep = fbm(u * 0.7 + 3.0, v * 0.7, seed + 11, 4)[..., None]
    sky = sky + np.array([0.0020, 0.0027, 0.0058], dtype=np.float32) * (0.4 + 1.2 * deep)

    # Nebulae: small clouds of glowing gas along the dust, pink where
    # they shine by themselves, with a blue one here and there.
    glow = np.zeros_like(sky)
    for k in range(9):
        a = rng.uniform(-1.9, 1.9)
        size = rng.uniform(0.018, 0.05) * (1.6 if k < 2 else 1.0)
        b = rng.normal(0.0, 0.05)
        da, dd = along - a, d - b
        r2 = (da * da + dd * dd) / (size * size)
        if r2.min() > 6.0:
            continue
        shape = fbm(along * 22.0 + k, d * 22.0 + 3.0 * k, seed + 20 + k, 4, 0.6)
        body = np.exp(-r2 * (0.5 + 1.2 * shape)) * (0.3 + 1.2 * shape)
        colour = np.array([1.0, 0.22, 0.38], dtype=np.float32) if k % 4 else np.array([0.35, 0.55, 1.0], dtype=np.float32)
        glow += (0.05 * body)[..., None] * (colour + 0.5 * np.exp(-r2 * 6.0)[..., None]) * (0.35 + 0.65 * clear[..., 1:2])
    sky = sky + glow

    # Other galaxies: one near enough to show its arms, and a few smudges.
    span = int(0.20 * height)
    far = tilted(galaxy(2 * span, seed + 30), span, 58.0, 34.0) * 0.22
    gx, gy = int(spiral[0] * width), int(spiral[1] * height)
    sky[gy - span // 2:gy - span // 2 + span, gx - span // 2:gx - span // 2 + span] += far
    # (No bright star is put in front of it: it would be taken for part
    # of the galaxy, and a galaxy with specks on it for a rough one.)
    shy = np.zeros((height, width), dtype=np.float32)
    shy[gy - span // 2:gy - span // 2 + span, gx - span // 2:gx - span // 2 + span] = np.clip(far.max(axis=2) / 0.004, 0.0, 1.0)
    for k in range(5):
        cx, cy, size = rng.uniform(0.05, 0.95) * width, rng.uniform(0.05, 0.95) * height, rng.uniform(0.006, 0.012) * height
        lean, flat = rng.uniform(0.0, math.pi), rng.uniform(0.25, 0.8)
        box = int(size * 5)
        x0, y0 = int(cx) - box, int(cy) - box
        if x0 < 0 or y0 < 0 or x0 + 2 * box >= width or y0 + 2 * box >= height:
            continue
        yy, xx = np.meshgrid(np.arange(2 * box) + y0 - cy, np.arange(2 * box) + x0 - cx, indexing="ij")
        pa, pb = xx * math.cos(lean) + yy * math.sin(lean), (-xx * math.sin(lean) + yy * math.cos(lean)) / flat
        smudge = np.exp(-np.sqrt(pa * pa + pb * pb) / (0.45 * size)) * 0.05 * (0.25 + clear[y0:y0 + 2 * box, x0:x0 + 2 * box, 1])
        sky[y0:y0 + 2 * box, x0:x0 + 2 * box] += smudge[..., None] * np.array([1.0, 0.88, 0.72], dtype=np.float32)

    # Stars. They crowd where the Milky Way is bright and thin out behind
    # its dust, and there are always many more faint ones than bright.
    seen = np.clip(light * clear[..., 1] * 0.6, 0.0, 1.0)
    count = int(width * height * 0.09)
    xs, ys = rng.random(count) * (width - 1), rng.random(count) * (height - 1)
    keep = rng.random(count) < 0.028 + 0.972 * seen[ys.astype(int), xs.astype(int)]
    xs, ys = xs[keep], ys[keep]
    flux = 0.022 * (1.0 - rng.random(len(xs))) ** (-1.0 / 1.15)
    flux = np.minimum(flux, 40.0) * np.exp(-dust[ys.astype(int), xs.astype(int)] * 0.6)
    over = shy[ys.astype(int), xs.astype(int)]
    flux = flux * (1.0 - over) + np.minimum(0.4 * flux, 0.03) * over
    kinds = np.array([[0.62, 0.76, 1.0], [0.85, 0.91, 1.0], [1.0, 0.98, 0.94], [1.0, 0.90, 0.72], [1.0, 0.74, 0.50], [1.0, 0.60, 0.42]], dtype=np.float32)
    colours = kinds[rng.choice(len(kinds), len(xs), p=[0.10, 0.24, 0.30, 0.20, 0.11, 0.05])]
    # (Faint stars are paler: the eye, and film, lose their colour.)
    pale = np.clip(flux / 0.25, 0.0, 1.0)[:, None]
    colours = (1.0 - pale) * (0.6 * colours + 0.4) + pale * colours
    stars = np.zeros((height, width, 3), dtype=np.float32)
    x0, y0 = np.floor(xs).astype(int), np.floor(ys).astype(int)
    fx, fy = (xs - x0)[:, None], (ys - y0)[:, None]
    value = colours * flux[:, None]
    for dy, dx, share in ((0, 0, (1 - fx) * (1 - fy)), (0, 1, fx * (1 - fy)), (1, 0, (1 - fx) * fy), (1, 1, fx * fy)):
        np.add.at(stars, (np.minimum(y0 + dy, height - 1), np.minimum(x0 + dx, width - 1)), value * share)
    # A lens does not bring a star to a point: each has a small soft disc,
    # and the bright ones a faint wide glow.
    unit = width / 1920.0
    bright = np.where(stars.max(axis=2, keepdims=True) > 0.6, stars, 0.0)
    return (sky + 0.55 * stars + 0.45 * blur(stars, 1.0 * unit) + 0.10 * blur(bright, 2.0 * unit) + 0.05 * blur(bright, 8.0 * unit)).astype(np.float32)


# --- Worlds -----------------------------------------------------------------
# Each is a unit sphere to scale and turn: its material is drawn in the
# sphere's own coordinates, with the poles on Z.

def _unit_sphere(tree):
    """The texture coordinate of a unit sphere, and its latitude as -1..1."""
    coords = tree.nodes.new("ShaderNodeTexCoord")
    split = tree.nodes.new("ShaderNodeSeparateXYZ")
    tree.links.new(coords.outputs["Object"], split.inputs[0])
    latitude = math_node(tree, "MULTIPLY", math_node(tree, "ARCSINE", remap(tree, split.outputs["Z"], -1.0, 1.0, -1.0, 1.0)), 2.0 / math.pi)
    return coords.outputs["Object"], latitude


def _noise(tree, vector, scale, squash=1.0, detail=6.0, roughness=0.55, distortion=0.0, shift=0.0):
    """Noise on the sphere, `squash` times finer from pole to pole than
    round the middle: weather drawn out along the wind."""
    place = tree.nodes.new("ShaderNodeMapping")
    place.inputs["Scale"].default_value = (scale, scale, scale * squash)
    place.inputs["Location"].default_value = (shift, shift * 0.7, shift * 1.3)
    tree.links.new(vector, place.inputs["Vector"])
    node = tree.nodes.new("ShaderNodeTexNoise")
    node.inputs["Scale"].default_value = 1.0
    node.inputs["Detail"].default_value = detail
    node.inputs["Roughness"].default_value = roughness
    node.inputs["Distortion"].default_value = distortion
    tree.links.new(place.outputs[0], node.inputs["Vector"])
    return node.outputs[0]


# A giant planet's clouds are not drawn on it in a shader: they are
# painted as a picture of the whole globe, by letting its winds stir
# them (`stirred`, `giant_map`), and the picture is wrapped round the
# sphere (`gas_giant`).

def globe_grid(width, height):
    """The longitude of every column and the latitude of every row
    (radians, rows from the south pole) of a map of a whole globe."""
    lon = ((np.arange(width, dtype=np.float32) + 0.5) / width * 2.0 - 1.0) * math.pi
    lat = ((np.arange(height, dtype=np.float32) + 0.5) / height - 0.5) * math.pi
    return lon, lat


def on_globe(lon, lat):
    """The point of the unit sphere at a longitude and latitude."""
    return np.cos(lat) * np.cos(lon), np.cos(lat) * np.sin(lon), np.sin(lat)


def _oval(x, y, z, place, wide, tall):
    """How far points of the unit sphere are from the middle of an oval
    lying on it at `place`, `wide` east to west and `tall` north to south
    (radians): squared, and 1 at its edge."""
    centre = np.array(place, dtype=np.float64)
    centre /= np.linalg.norm(centre)
    east = np.cross([0.0, 0.0, 1.0], centre)
    east /= np.linalg.norm(east)
    north = np.cross(centre, east)
    de = ((x - centre[0]) * east[0] + (y - centre[1]) * east[1] + (z - centre[2]) * east[2]) / wide
    dn = ((x - centre[0]) * north[0] + (y - centre[1]) * north[1] + (z - centre[2]) * north[2]) / tall
    behind = x * centre[0] + y * centre[1] + z * centre[2] < 0.0
    return np.where(behind, 99.0, de * de + dn * dn).astype(np.float32)


def stirred(jets, churn, storms=(), turns=1.0, steps=64, seed=1, grid=2048):
    """Where the cloud at each point of a globe came from, after the
    planet's winds have had their way with it for a while: how far east
    and how far north of where it is now (radians), as two maps of the
    whole globe, `grid` texels wide.

    The wind is three things. `jets` (a function of latitude, radians,
    giving the eastward speed) blow round the planet, one way and then
    the other from belt to belt. `churn` is a list of (size, speed,
    squash) eddies: whirls that stay where they are while the jets
    stream past, `size` planet radii across and `squash` times narrower
    from north to south. `storms` are great ovals, (place, wide, tall,
    spin), turning all of a piece like a wheel. The clouds are then
    followed backwards along the wind for `turns`, in `steps` steps.
    Where a jet runs fast they are drawn out into long streaks; in the
    slack water between two jets they are wound up in the eddies, and
    round a storm they are wound into its collar.

    (A step has to be shorter than the smallest eddy the fastest jet
    crosses in it, or the clouds are scattered instead of carried.)
    """
    from concurrent.futures import ThreadPoolExecutor
    rng = np.random.default_rng(seed)
    gw, gh = grid, grid // 2
    lon, lat = globe_grid(gw, gh)
    x, y, z = on_globe(lon[None, :], lat[:, None])
    one = rolling(seed + 100, octaves=((4, 1.0),))
    # The wind is the slope of this: so it neither piles cloud up nor
    # leaves a hole anywhere.
    stream = np.zeros((gh, gw), dtype=np.float32)
    for size, speed, squash in churn:
        # (The block has four cells a repeat.)
        f = 1.0 / (4.0 * size)
        shift = rng.uniform(0.0, 1.0, 3)
        stream += probe(one, x * f + shift[0], y * f + shift[1], z * f * squash + shift[2]) * (speed * size)
    for place, wide, tall, spin in storms:
        r2 = _oval(x, y, z, place, wide, tall)
        stream += (spin * tall * np.where(r2 < 1.0, 1.0 - 0.5 * r2, 0.5 * np.exp(1.0 - np.minimum(r2, 60.0)))).astype(np.float32)
    dlat, dlon = math.pi / gh, 2.0 * math.pi / gw
    d_lat = np.gradient(stream, dlat, axis=0)
    d_lon = (np.roll(stream, -1, axis=1) - np.roll(stream, 1, axis=1)) / (2.0 * dlon)
    cos = np.maximum(np.cos(lat)[:, None], 0.05)
    # (Still at the very poles, where a map of the globe comes to a point.)
    calm = np.clip((math.pi / 2.0 - np.abs(lat)) / math.radians(6.0), 0.0, 1.0)[:, None] ** 2
    # Texels of the map a unit of time, eastward and northward.
    rate = np.stack([(-d_lat + jets(lat)[:, None]) * calm / cos / dlon, d_lon / cos * calm / dlat], axis=-1).astype(np.float32).reshape(-1, 2)

    def wind(px, py):
        x0, y0 = np.floor(px), np.floor(py)
        fx, fy = (px - x0)[..., None], (py - y0)[..., None]
        x0, y0 = x0.astype(np.int32) % gw, np.clip(y0.astype(np.int32), 0, gh - 1)
        x1, y1 = (x0 + 1) % gw, np.minimum(y0 + 1, gh - 1)
        return ((rate[y0 * gw + x0] * (1.0 - fx) + rate[y0 * gw + x1] * fx) * (1.0 - fy)
                + (rate[y1 * gw + x0] * (1.0 - fx) + rate[y1 * gw + x1] * fx) * fy)

    dt = turns / steps

    def follow(rows):
        py, px = np.meshgrid(np.arange(rows.start, rows.stop, dtype=np.float32), np.arange(gw, dtype=np.float32), indexing="ij")
        home_x, home_y = px.copy(), py.copy()
        for _ in range(steps):
            k = wind(px, py)
            k = wind(px - 0.5 * dt * k[..., 0], py - 0.5 * dt * k[..., 1])
            px = px - dt * k[..., 0]
            py = np.clip(py - dt * k[..., 1], 0.0, gh - 1.0)
        return (px - home_x) * dlon, (py - home_y) * dlat

    chunks = [slice(a, min(gh, a + 32)) for a in range(0, gh, 32)]
    with ThreadPoolExecutor(16) as pool:
        parts = list(pool.map(follow, chunks))
    return np.concatenate([p[0] for p in parts]), np.concatenate([p[1] for p in parts])


def _upwind(east, north, width, rows):
    """For some rows of a map of the globe `width` wide: the point of the
    sphere each texel's cloud came from (given the two maps `stirred`
    made), its latitude, and how far apart neighbouring texels' clouds
    started, on the sphere and in latitude alone."""
    gh, gw = east.shape
    height = width // 2
    lon, _ = globe_grid(width, height)
    lat = ((np.arange(rows.start - 1, rows.stop + 1, dtype=np.float32) + 0.5) / height - 0.5) * math.pi
    # (The wind's map is coarser than the picture: read it between its texels.)
    gx = (np.arange(width, dtype=np.float32) + 0.5) * gw / width - 0.5
    gy = (np.arange(rows.start - 1, rows.stop + 1, dtype=np.float32) + 0.5) * gh / height - 0.5
    x0, y0 = np.floor(gx).astype(np.int64), np.clip(np.floor(gy).astype(np.int64), 0, gh - 2)
    fx, fy = (gx - np.floor(gx))[None, :], np.clip(gy - y0, 0.0, 1.0)[:, None]
    x0, x1 = x0 % gw, (x0 + 1) % gw

    def between(field):
        return ((field[y0][:, x0] * (1.0 - fx) + field[y0][:, x1] * fx) * (1.0 - fy)
                + (field[y0 + 1][:, x0] * (1.0 - fx) + field[y0 + 1][:, x1] * fx) * fy)

    from_lat = np.clip(lat[:, None] + between(north), -math.pi / 2.0, math.pi / 2.0)
    px, py, pz = on_globe(lon[None, :] + between(east), from_lat)

    def apart(a):
        return np.maximum(np.abs(a[1:-1] - np.roll(a[1:-1], 1, axis=1)), np.maximum(np.abs(a[2:] - a[1:-1]), np.abs(a[1:-1] - a[:-2])))

    spread = np.maximum(np.maximum(apart(px), apart(py)), apart(pz))
    return px[1:-1], py[1:-1], pz[1:-1], from_lat[1:-1], spread, apart(from_lat)


def _painted(width, paint):
    """A map of the globe `width` wide, painted a few rows at a time by
    `paint(rows)`, several lots at once."""
    from concurrent.futures import ThreadPoolExecutor
    height = width // 2
    step = max(8, (1 << 20) // width)
    chunks = [slice(a, min(height, a + step)) for a in range(0, height, step)]
    with ThreadPoolExecutor(12) as pool:
        return np.concatenate(list(pool.map(paint, chunks)))


def belts(bands, edge=0.02, grain=0.07, seed=3, count=4096):
    """The colour at every latitude, south pole to north: `bands` are
    [(where it ends, 0..1, colour), ...], each run into the next over
    about `edge` (no two edges are alike), and each with finer stripes
    of its own. Given as a stack of `count` colours blurred more and
    more: level n is for reading through a blur 2**n of them wide."""
    from kit import srgb
    rng = np.random.default_rng(seed)
    t = (np.arange(count, dtype=np.float32) + 0.5) / count
    out = np.empty((count, 3), dtype=np.float32)
    out[:] = srgb(bands[0][1])
    for (upto, _), (_, colour) in zip(bands, bands[1:]):
        s = np.clip((t - upto) / (edge * rng.uniform(0.3, 1.6)) + 0.5, 0.0, 1.0)
        s = (s * s * (3.0 - 2.0 * s))[:, None]
        out = out * (1.0 - s) + np.array(srgb(colour), dtype=np.float32) * s
    stripes = np.zeros(count, dtype=np.float32)
    for cells, weight in ((24, 0.5), (60, 0.45), (150, 0.4), (400, 0.3), (1000, 0.2)):
        knots = rng.normal(size=cells + 2).astype(np.float32)
        low = np.floor(t * cells).astype(int)
        f = t * cells - low
        f = f * f * (3.0 - 2.0 * f)
        stripes += weight * (knots[low] * (1.0 - f) + knots[low + 1] * f)
    out = out * (1.0 + grain * stripes)[:, None]
    levels = [out]
    for n in range(1, 9):
        half = 2 ** (n - 1)
        kernel = np.exp(-0.5 * (np.arange(-3 * half, 3 * half + 1) / half) ** 2)
        kernel /= kernel.sum()
        padded = np.pad(out, ((3 * half, 3 * half), (0, 0)), mode="edge")
        levels.append(np.stack([np.convolve(padded[:, c], kernel, mode="valid") for c in range(3)], axis=-1).astype(np.float32))
    return np.stack(levels)


def giant_map(width, bands, speed=0.5, churn=1.0, storms=(), stains=(), calm=86.0, grain=1.0, edge=0.02, seed=1):
    """The cloud tops of a giant planet as a picture of the whole globe
    (width/2 x width x 3, rows from the south pole, linear light).

    `bands` are its belts and zones from the south pole to the north, as
    [(where it ends, 0..1, colour), ...], run into one another over about
    `edge`. A jet runs along every edge, eastward and westward by turns,
    at `speed`;
    there are eddies everywhere, `churn` times the usual; and the jets
    die away by `calm` degrees from the equator. `storms` are ovals,
    (place on the unit sphere, wide, tall, spin, colour, how strongly
    coloured), sizes in radians; each is moved to the nearest slack water
    between two jets and turns the way the jets either side of it roll
    it. `stains` are (colour, amount, size, how rare): patches of another
    colour for the wind to draw out. All of that is then stirred (see
    `stirred`).

    Each texel is given the colour of the place its cloud came from.
    Where the wind has drawn a patch out thin, what was a texel's width
    of cloud is now many texels long and less than one wide, and reading
    it off at single points gives sand; so each texel also works out how
    far apart its neighbours' clouds started, and anything finer than
    that is smoothed away, the way real mixing does it.
    """
    from kit import srgb
    edges = np.array([0.0] + [upto for upto, _ in bands])
    limit = math.radians(calm)

    def jets(lat):
        between = np.interp(lat / math.pi + 0.5, edges, np.arange(len(edges)))
        return (speed * np.cos(math.pi * between) * np.clip((limit - np.abs(lat)) / math.radians(30.0), 0.0, 1.0)).astype(np.float32)

    placed = []
    for place, wide, tall, spin, colour, amount in storms:
        place = np.array(place, dtype=np.float64) / np.linalg.norm(place)
        lat, lon = math.asin(place[2]), math.atan2(place[1], place[0])
        near = np.linspace(lat - 0.15, lat + 0.15, 3001)
        blow = jets(near)
        slack = np.nonzero(np.sign(blow[1:]) != np.sign(blow[:-1]))[0]
        if len(slack):
            at = slack[np.argmin(np.abs(near[slack] - lat))]
            lat, spin = near[at], abs(spin) * (1.0 if blow[at + 1] > blow[at] else -1.0)
        placed.append(((math.cos(lat) * math.cos(lon), math.cos(lat) * math.sin(lon), math.sin(lat)), wide, tall, spin, np.array(srgb(colour), dtype=np.float32), amount))
    eddies = [(0.22, 0.05 * churn, 2.0), (0.11, 0.09 * churn, 1.5), (0.05, 0.08 * churn, 1.2), (0.025, 0.05 * churn, 1.0)]
    east, north = stirred(jets, eddies, [storm[:4] for storm in placed], steps=max(64, int(128 * speed)), seed=seed, grid=min(width, 2048))
    hills = rolling(seed + 7, octaves=((4, 1.0),))
    profile = belts(bands, edge, seed=seed + 3)
    count = profile.shape[1]
    stains = [(np.array(srgb(colour), dtype=np.float32), amount, size, rare) for colour, amount, size, rare in stains]
    # Patches of thicker and thinner cloud for the wind to draw out, large
    # to small: (how far across in radii, how strong).
    patches = [(0.50, 0.16), (0.22, 0.15), (0.10, 0.13), (0.045, 0.10), (0.020, 0.07), (0.009, 0.05)]

    def paint(rows):
        px, py, pz, from_lat, spread, spread_lat = _upwind(east, north, width, rows)

        def drawn(across, shift, squash=1.0):
            # (Gone by the time a texel's spread is a third of a patch.)
            f = 1.0 / (4.0 * across)
            return probe(hills, px * f + shift, py * f + shift * 0.37, pz * f * squash + shift * 0.71) * np.clip(1.5 - spread / (0.25 * across), 0.0, 1.0)

        level = np.clip(np.log2(np.maximum(spread_lat / math.pi * count, 1.0)), 0.0, profile.shape[0] - 1.001)
        l0 = np.floor(level).astype(np.int64)
        lf = (level - l0)[..., None]
        at = np.clip(from_lat / math.pi + 0.5, 0.0, 1.0) * (count - 1)
        low = np.floor(at).astype(np.int64)
        f = (at - low)[..., None]
        high = np.minimum(low + 1, count - 1)
        colour = ((profile[l0, low] * (1.0 - f) + profile[l0, high] * f) * (1.0 - lf)
                  + (profile[l0 + 1, low] * (1.0 - f) + profile[l0 + 1, high] * f) * lf)
        tone = 0.0
        for k, (across, strength) in enumerate(patches):
            tone = tone + strength * grain * drawn(across, 0.11 + 0.23 * k, 1.6 if k < 2 else 1.0)
        colour = colour * (1.0 + tone)[..., None]
        for tint, amount, size, rare in stains:
            mask = (np.clip((drawn(size, 0.77, 1.6) + 0.5 * drawn(size * 0.4, 0.31) - rare) / 0.3, 0.0, 1.0) * amount)[..., None]
            colour = colour * (1.0 - mask) + tint * mask
        for place, wide, tall, _, tint, amount in placed:
            mask = np.clip(1.3 - _oval(px, py, pz, place, wide, tall) / 0.6, 0.0, 1.0) * amount * np.clip(1.5 - spread / (0.25 * tall), 0.0, 1.0)
            colour = colour * (1.0 - mask[..., None]) + tint * (mask * (1.0 + 0.6 * tone))[..., None]
        return colour.astype(np.float32)

    return np.clip(_painted(width, paint), 0.0, 4.0)


def globe_image(name, picture):
    """A picture of a whole globe (rows from the south pole, linear light,
    three layers or four) as a Blender image."""
    height, width = picture.shape[:2]
    image = bpy.data.images.new(name, width, height, alpha=picture.shape[2] == 4, float_buffer=True)
    # (A fourth layer is a map of its own, not how see-through the colours are.)
    image.alpha_mode = "CHANNEL_PACKED"
    pixels = np.ones((height, width, 4), dtype=np.float32)
    pixels[..., :picture.shape[2]] = picture
    image.pixels.foreach_set(pixels.ravel())
    image.pack()
    return image


def wrapped(tree, image):
    """`image`, a picture of a whole globe, wrapped round a unit sphere
    (poles on Z): the node to take its colour from."""
    vector, latitude = _unit_sphere(tree)
    split = tree.nodes.new("ShaderNodeSeparateXYZ")
    tree.links.new(vector, split.inputs[0])
    lon = math_node(tree, "ARCTAN2", split.outputs["Y"], split.outputs["X"])
    place = tree.nodes.new("ShaderNodeCombineXYZ")
    tree.links.new(remap(tree, lon, -math.pi, math.pi), place.inputs["X"])
    tree.links.new(remap(tree, latitude, -1.0, 1.0), place.inputs["Y"])
    picture = tree.nodes.new("ShaderNodeTexImage")
    picture.image = image
    picture.interpolation = "Cubic"
    picture.extension = "REPEAT"
    tree.links.new(place.outputs[0], picture.inputs["Vector"])
    return picture


def gas_giant(name, picture):
    """A giant planet: cloud tops with no gloss to them, their colours
    read off `picture` (see `giant_map`)."""
    mat = material(name, "#d8c8a0", roughness=0.9, specular_ior_level=0.05)
    tree = mat.node_tree
    tree.links.new(wrapped(tree, globe_image(name, picture)).outputs["Color"], principled(mat).inputs["Base Color"])
    return mat


def ring_material(name, inner, outer, colours, parts, towards=None, shine=1.0):
    """Rings: a sheet of ice with gaps in it. `parts` gives how solid it
    is from the inner edge to the outer as [(position 0..1, 0..1), ...];
    a finer grain of ringlets is added to that. Sunlight both bounces off
    it and comes through it, so it shows from either side, and where it
    is thin the stars and its own planet show through.

    A flat sheet lit at a low angle is dim; rings are not, because they
    are not a sheet but a cloud of lumps, each with a face to the sun.
    `towards` (a direction in the scene, part of the way from the rings'
    own normal to the sun) is the way they are shaded as if they faced.
    `shine` is how much of their light they pass on to the planet's
    night side, which they would otherwise light like a second day."""
    mat = bpy.data.materials.new(name)
    tree = tree_of(mat)
    tree.nodes.clear()
    out = tree.nodes.new("ShaderNodeOutputMaterial")
    x, y = coordinate(tree, "X"), coordinate(tree, "Y")
    radius = math_node(tree, "SQRT", math_node(tree, "ADD", math_node(tree, "MULTIPLY", x, x), math_node(tree, "MULTIPLY", y, y)))
    t = remap(tree, radius, inner, outer)
    solid = color_ramp(tree, [(position, (amount, amount, amount)) for position, amount in parts], "LINEAR")
    tree.links.new(t, solid.inputs[0])
    grain = []
    for scale, low, high in ((90.0, 0.55, 1.25), (420.0, 0.75, 1.2)):
        fine = tree.nodes.new("ShaderNodeTexNoise")
        fine.noise_dimensions = "1D"
        fine.inputs["Scale"].default_value = scale
        fine.inputs["Detail"].default_value = 3.0
        tree.links.new(t, fine.inputs["W"])
        grain.append(remap(tree, fine.outputs[0], 0.25, 0.75, low, high))
    amount = math_node(tree, "MINIMUM", math_node(tree, "MULTIPLY", solid.outputs["Color"], math_node(tree, "MULTIPLY", grain[0], grain[1])), 1.0)
    shade = color_ramp(tree, colours, "LINEAR")
    tree.links.new(t, shade.inputs[0])
    tone = tree.nodes.new("ShaderNodeHueSaturation")
    tree.links.new(shade.outputs["Color"], tone.inputs["Color"])
    value = remap(tree, grain[0], 0.55, 1.25, 0.82, 1.1)
    if shine != 1.0:
        path = tree.nodes.new("ShaderNodeLightPath")
        value = math_node(tree, "MULTIPLY", value, remap(tree, path.outputs["Is Diffuse Ray"], 0.0, 1.0, 1.0, shine))
    tree.links.new(value, tone.inputs["Value"])
    bounce, through = tree.nodes.new("ShaderNodeBsdfDiffuse"), tree.nodes.new("ShaderNodeBsdfTranslucent")
    for node in (bounce, through):
        tree.links.new(tone.outputs["Color"], node.inputs["Color"])
    if towards is not None:
        facing = tree.nodes.new("ShaderNodeCombineXYZ")
        for socket, value in zip(facing.inputs, towards):
            socket.default_value = value
        tree.links.new(facing.outputs[0], bounce.inputs["Normal"])
    both = tree.nodes.new("ShaderNodeMixShader")
    both.inputs[0].default_value = 0.35
    tree.links.new(bounce.outputs[0], both.inputs[1])
    tree.links.new(through.outputs[0], both.inputs[2])
    tree.links.new(both.outputs[0], out.inputs["Surface"])
    see_through(tree, both.outputs[0], amount)
    return mat


def cratered(name, light="#a39c90", dark="#5d5a56", craters=1.0, size=1.0, relief=0.0):
    """An airless moon: pale highlands and darker plains, and craters of
    every size, each a bowl with a raised rim, the big ones few and
    shallow for their width, the small ones many.

    With `relief` the ground really is moved (by that many times its true
    height, on a sphere with enough faces to move), so rims throw shadows
    along the edge of night. Without, the craters are only shading, which
    is enough for a moon a few dozen pixels across.
    """
    mat = material(name, light, roughness=0.92, specular_ior_level=0.1)
    tree = mat.node_tree
    vector, _ = _unit_sphere(tree)
    plains = _noise(tree, vector, 1.5 * size, 1.0, 7.0, 0.6, 0.6)
    lowland = remap(tree, plains, 0.42, 0.56, 1.0, 0.0)
    colour = mix_color(tree, lowland, light, dark)
    # Rolling ground: rough in the highlands, smooth where lava has filled
    # the low places.
    hills = _noise(tree, vector, 5.0 * size, 1.0, 8.0, 0.62, 0.0, 3.0)
    height = math_node(tree, "ADD", math_node(tree, "MULTIPLY", plains, 0.012),
                       math_node(tree, "MULTIPLY", math_node(tree, "MULTIPLY", math_node(tree, "SUBTRACT", hills, 0.5), 0.010), math_node(tree, "SUBTRACT", 1.15, lowland)))
    for scale, share, deep in ((1.25, 0.34, 0.020), (2.3, 0.40, 0.017), (4.4, 0.46, 0.011), (8.6, 0.5, 0.0062), (17.0, 0.55, 0.0033),
                               (35.0, 0.6, 0.0017), (72.0, 0.6, 0.0009)):
        cells = tree.nodes.new("ShaderNodeTexVoronoi")
        cells.inputs["Scale"].default_value = scale * size
        cells.inputs["Randomness"].default_value = 1.0
        shifted = tree.nodes.new("ShaderNodeVectorMath")
        shifted.operation = "ADD"
        tree.links.new(vector, shifted.inputs[0])
        shifted.inputs[1].default_value = (scale * 0.37, scale * 0.11, scale * 0.23)
        tree.links.new(shifted.outputs[0], cells.inputs["Vector"])
        chance = tree.nodes.new("ShaderNodeSeparateColor")
        tree.links.new(cells.outputs["Color"], chance.inputs[0])
        # Each cell has a crater or it does not; each crater has its own
        # width, and its own age (old ones are worn nearly flat).
        t = math_node(tree, "DIVIDE", cells.outputs["Distance"], remap(tree, chance.outputs[1], 0.0, 1.0, 0.13, 0.40))
        bowl = color_ramp(tree, [(0.0, (0.10, 0.10, 0.10)), (0.22, (0.14, 0.14, 0.14)), (0.40, (0.52, 0.52, 0.52)), (0.47, (0.80, 0.80, 0.80)),
                                 (0.52, (0.86, 0.86, 0.86)), (0.60, (0.70, 0.70, 0.70)), (0.74, (0.62, 0.62, 0.62)), (1.0, (0.6, 0.6, 0.6))], "B_SPLINE")
        tree.links.new(remap(tree, t, 0.0, 2.0), bowl.inputs[0])
        there = math_node(tree, "MULTIPLY", remap(tree, chance.outputs[0], 1.0 - share - 0.02, 1.0 - share, 0.0, 1.0),
                          remap(tree, chance.outputs[2], 0.0, 1.0, 0.35, 1.0))
        dent = math_node(tree, "MULTIPLY", math_node(tree, "SUBTRACT", bowl.outputs["Color"], 0.6), there)
        height = math_node(tree, "ADD", height, math_node(tree, "MULTIPLY", dent, deep * craters / 0.5))
        # Fresh rock thrown out round the rim is paler.
        colour = mix_color(tree, remap(tree, dent, 0.02, 0.24, 0.0, 0.20), colour, "#d9d4c8")
    dust = _noise(tree, vector, 120.0 * size, 1.0, 4.0, 0.7)
    height = math_node(tree, "ADD", height, math_node(tree, "MULTIPLY", dust, 0.0006))
    shader = principled(mat)
    tree.links.new(colour, shader.inputs["Base Color"])
    if relief > 0.0:
        move = tree.nodes.new("ShaderNodeDisplacement")
        move.inputs["Midlevel"].default_value = 0.0
        move.inputs["Scale"].default_value = relief
        tree.links.new(height, move.inputs["Height"])
        out = next(n for n in tree.nodes if n.type == "OUTPUT_MATERIAL")
        tree.links.new(move.outputs[0], out.inputs["Displacement"])
        mat.displacement_method = "BOTH"
    else:
        shading = tree.nodes.new("ShaderNodeBump")
        shading.inputs["Strength"].default_value = 1.0
        shading.inputs["Distance"].default_value = 2.2
        tree.links.new(height, shading.inputs["Height"])
        tree.links.new(shading.outputs["Normal"], shader.inputs["Normal"])
    return mat


def ocean_map(width, seed=0, level=0.12):
    """A world with seas, as a picture of the whole globe (width/2 x
    width x 4, rows from the south pole, linear light; the fourth layer
    is 1 on open water and 0 elsewhere, for the shine).

    Continents and islands with ragged coasts (higher `level`, less
    land); seas that pale over the shallows; land coloured by its
    climate, which follows the latitude and how much rain it gets
    (forest, desert, grass, taiga, tundra), with bare rock and snow on
    the mountains; and ice over both poles.
    """
    from kit import srgb
    height = width // 2
    one = rolling(seed + 40, octaves=((4, 1.0),))
    shifts = np.random.default_rng(seed).uniform(0.0, 1.0, (12, 3))

    def shade(*stops):
        return [(at, np.array(srgb(colour), dtype=np.float32)) for at, colour in stops]

    def ramp(value, stops):
        out = np.empty(value.shape + (3,), dtype=np.float32)
        out[:] = stops[0][1]
        for (a, _), (b, high) in zip(stops, stops[1:]):
            t = np.clip((value - a) / (b - a), 0.0, 1.0)[..., None]
            out = out * (1.0 - t) + high * t
        return out

    water = shade((0.0, "#2b8a9c"), (0.012, "#17688c"), (0.05, "#0f4a7a"), (0.2, "#082c5a"), (0.6, "#051d42"))
    wet = shade((0.0, "#2c5a2b"), (14.0, "#3a6630"), (24.0, "#7f8546"), (36.0, "#55743a"), (52.0, "#3f5a38"), (64.0, "#465743"), (72.0, "#8a8770"))
    dry = shade((0.0, "#4a6a30"), (12.0, "#9c9152"), (20.0, "#c7a56d"), (32.0, "#b89661"), (42.0, "#9a9058"), (56.0, "#5f6a45"), (72.0, "#8a8770"))
    rock, snow = np.array(srgb("#77695a"), dtype=np.float32), np.array(srgb("#eef3f7"), dtype=np.float32)

    def paint(rows):
        lon, lat = globe_grid(width, height)
        lat = lat[rows][:, None]
        x, y, z = on_globe(lon[None, :], lat)

        def hills(across, k, bend=(0.0, 0.0, 0.0)):
            f = 1.0 / (4.0 * across)
            return probe(one, (x + bend[0]) * f + shifts[k, 0], (y + bend[1]) * f + shifts[k, 1], (z + bend[2]) * f + shifts[k, 2])

        # (Bent before it is drawn, so that coasts have capes and gulfs.)
        bend = [0.22 * hills(0.6, k) for k in (0, 1, 2)]
        rise = (hills(1.5, 3, bend) + 0.5 * hills(0.7, 4, bend) + 0.26 * hills(0.3, 5, bend) + 0.13 * hills(0.13, 6) + 0.07 * hills(0.06, 7)
                + 0.035 * hills(0.028, 8))
        up = rise - level
        zone = np.abs(np.degrees(lat)) + 9.0 * hills(0.5, 9) + 3.0 * hills(0.1, 6)
        rain = np.clip(0.5 + 1.1 * hills(0.6, 10) + 0.5 * hills(0.2, 11), 0.0, 1.0)[..., None]
        land = ramp(zone, dry) * (1.0 - rain) + ramp(zone, wet) * rain
        land = land * (0.86 + 0.5 * hills(0.045, 7) * hills(0.11, 8))[..., None]
        high = np.clip((up - 0.34) / 0.2, 0.0, 1.0)[..., None]
        land = land * (1.0 - 0.8 * high) + rock * 0.8 * high
        white = np.clip((up - 0.62 + 0.004 * zone) / 0.06, 0.0, 1.0)[..., None]
        land = land * (1.0 - white) + snow * white
        shore = np.clip(up / 0.006 + 0.5, 0.0, 1.0)[..., None]
        colour = ramp(-up, water) * (1.0 - shore) + land * shore
        frozen = np.clip((zone - 76.0 + 26.0 * np.clip(up, -0.1, 0.4)) / 2.5, 0.0, 1.0)[..., None]
        colour = colour * (1.0 - frozen) + snow * (0.92 + 0.3 * hills(0.05, 7))[..., None] * frozen
        return np.concatenate([colour, (1.0 - shore) * (1.0 - frozen)], axis=-1).astype(np.float32)

    return _painted(width, paint)


def weather_map(width, cover=0.5, seed=0):
    """The weather of a world with seas, as a map of the whole globe
    (width/2 x width, rows from the south pole): how thick the cloud is
    over each place, 0..1, with about `cover` of the sky clouded.

    Cloud is not a dye in the wind: it forms where air rises and is gone
    where it sinks, so most of it is left as it comes, cottony at every
    size. It gathers along the equator and along the storm tracks half
    way to the poles, and clears over the deserts' latitudes. Only the
    great depressions get to wind it up: a dozen whirls a couple of
    thousand kilometres across, each with a comma of cloud drawn into it
    (see `stirred`).
    """
    rng = np.random.default_rng(seed)
    lows = []
    for k in range(14):
        lat, lon = math.radians(rng.uniform(32.0, 62.0)) * (1.0 if k % 2 else -1.0), rng.uniform(-math.pi, math.pi)
        size = rng.uniform(0.10, 0.19)
        lows.append(((math.cos(lat) * math.cos(lon), math.cos(lat) * math.sin(lon), math.sin(lat)), size, size * 0.85, rng.uniform(0.30, 0.55) * (1.0 if lat > 0.0 else -1.0)))
    east, north = stirred(lambda lat: (0.05 * np.cos(lat)).astype(np.float32), [(0.5, 0.05, 1.0)], lows, steps=32, seed=seed, grid=min(width, 1024))
    one, puffs = rolling(seed + 50, octaves=((4, 1.0),)), billows(seed + 51)
    lift = 0.40 * (1.0 - 2.0 * cover)

    def paint(rows):
        px, py, pz, from_lat, spread, _ = _upwind(east, north, width, rows)

        def drawn(block, across, shift):
            f = 1.0 / (4.0 * across)
            return probe(block, px * f + shift, py * f + shift * 0.37, pz * f + shift * 0.71) * np.clip(1.5 - spread / (0.25 * across), 0.0, 1.0)

        thick = 0.0
        for k, (across, strength) in enumerate(((0.9, 0.40), (0.4, 0.40), (0.18, 0.36), (0.08, 0.30), (0.035, 0.24), (0.015, 0.18))):
            thick = thick + strength * drawn(one, across, 0.13 + 0.21 * k)
        degrees = np.abs(np.degrees(from_lat))
        thick = thick + 0.22 * np.exp(-(degrees / 7.0) ** 2) + 0.20 * np.exp(-((degrees - 50.0) / 14.0) ** 2) - 0.24 * np.exp(-((degrees - 24.0) / 9.0) ** 2)
        for place, wide, tall, _ in lows:
            thick = thick + 0.30 * np.exp(-_oval(px, py, pz, place, wide * 1.3, tall * 1.3))
        # Thin veils over most of it, with thick white only at the heart
        # of each system; and all of it broken into puffs.
        amount = np.clip((thick - lift) / 0.62 + 0.40, 0.0, 1.0) ** 1.8
        puff = 0.5 * drawn(puffs, 0.14, 0.4) + 0.5 * drawn(puffs, 0.045, 0.9)
        return np.clip(amount * (0.25 + 1.45 * puff), 0.0, 1.0).astype(np.float32)

    return _painted(width, paint)


def ocean_world(name, picture):
    """A world with seas, its colours read off `picture` (see
    `ocean_map`). The sea shines where the sun strikes it; the land does
    not."""
    mat = material(name, "#0a2a55", roughness=0.5)
    tree = mat.node_tree
    surface = wrapped(tree, globe_image(name, picture))
    shader = principled(mat)
    tree.links.new(surface.outputs["Color"], shader.inputs["Base Color"])
    # (Not a mirror: a sea is ruffled, and the sun's glint on it is a wide
    # soft sheen, not a lamp.)
    tree.links.new(remap(tree, surface.outputs["Alpha"], 0.0, 1.0, 0.9, 0.46), shader.inputs["Roughness"])
    return mat


def weather(name, picture, colour="#ffffff"):
    """A shell of cloud to go round a world, a little bigger than it,
    as thick over each place as `picture` says (see `weather_map`):
    white where it is thick, a veil where it is thin, and casting its
    shadow on the ground."""
    mat = bpy.data.materials.new(name)
    tree = tree_of(mat)
    tree.nodes.clear()
    tree.nodes.new("ShaderNodeOutputMaterial")
    thick = wrapped(tree, globe_image(name, np.repeat(picture[..., None], 3, axis=-1)))
    white = tree.nodes.new("ShaderNodeBsdfDiffuse")
    white.inputs["Color"].default_value = rgba(colour)
    see_through(tree, white.outputs[0], math_node(tree, "MULTIPLY", thick.outputs["Color"], 0.97))
    return mat


def air(name, colour, depth=0.25, height=0.012, top=1.07, radius=1.0, soaks=None):
    """The air round a world: what to fill a sphere `top` times the
    world's size with. Real air, not a painted rim: a gas that scatters
    `colour` and thins away upwards, by e for every `height` world radii.
    `depth` is how much of the light coming straight down through it is
    scattered on the way (in the colour it scatters most); `radius` is
    the world's size in the scene. `soaks` is (colour, depth) for a gas
    that also swallows light, all but that colour: methane, which is
    what makes an ice giant blue-green.

    Looking straight down you hardly see it. Towards the edge of the
    world you look through more and more of it, so the edge glows, and
    the glow fades into space over a few `height`s; and along the edge of
    night it is still lit where the ground below is already dark.
    """
    mat = bpy.data.materials.new(name)
    tree = tree_of(mat)
    tree.nodes.clear()
    out = tree.nodes.new("ShaderNodeOutputMaterial")
    coords = tree.nodes.new("ShaderNodeTexCoord")
    far = tree.nodes.new("ShaderNodeVectorMath")
    far.operation = "LENGTH"
    tree.links.new(coords.outputs["Object"], far.inputs[0])
    # (Never less than the ground: inside the world the sum would run
    # away, and though nothing is rendered there, the renderer asks.)
    above = math_node(tree, "MAXIMUM", math_node(tree, "SUBTRACT", math_node(tree, "MULTIPLY", far.outputs["Value"], top), 1.0), 0.0)
    thin = math_node(tree, "EXPONENT", math_node(tree, "DIVIDE", above, -height))
    gas = tree.nodes.new("ShaderNodeVolumeScatter")
    gas.phase = "RAYLEIGH"
    gas.inputs["Color"].default_value = rgba(colour)
    tree.links.new(math_node(tree, "MULTIPLY", thin, depth / (height * radius)), gas.inputs["Density"])
    volume = gas.outputs[0]
    if soaks is not None:
        dye = tree.nodes.new("ShaderNodeVolumeAbsorption")
        dye.inputs["Color"].default_value = rgba(soaks[0])
        tree.links.new(math_node(tree, "MULTIPLY", thin, soaks[1] / (height * radius)), dye.inputs["Density"])
        both = tree.nodes.new("ShaderNodeAddShader")
        tree.links.new(gas.outputs[0], both.inputs[0])
        tree.links.new(dye.outputs[0], both.inputs[1])
        volume = both.outputs[0]
    tree.links.new(volume, out.inputs["Volume"])
    return mat


# --- The sky at dusk ----------------------------------------------------------

def _eased(t):
    t = np.clip(t, 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def ice_layer(seed=8, along=(-1.5, 14.5), across=(0.5, 14.5), fine=(64, 256), cover=0.60, trail=1.6):
    """How much ice hangs where in a layer of high cloud, as a map in the
    wind's own coordinates: rows go down the wind (`fine[0]` to the
    layer's height above us), columns across it (`fine[1]`). Returns the
    map and where its first row and column lie.

    Ice forms in tufts and falls out of them into slower air, so every
    tuft trails a streak behind it. That is done here as it happens:
    walking down the wind, what there was a step ago is carried along,
    thinned a little, spread a little sideways and pushed a little off
    its line, and whatever forms here is added to it. So a streak has a
    thick end and a long tail that frays, which is what tells it from a
    stripe."""
    ds, dc = 1.0 / fine[0], 1.0 / fine[1]
    ns, nc = int((along[1] - along[0]) / ds), int((across[1] - across[0]) / dc)
    s, c = np.meshgrid(along[0] + ds * np.arange(ns, dtype=np.float32), across[0] + dc * np.arange(nc, dtype=np.float32), indexing="ij")
    # Where it forms: in patches, each a crowd of tufts, and out of each
    # tuft, threads. (A thread comes from the same spot for as long as
    # its tuft lasts, or it would be smeared into its neighbours.)
    patch = _eased((fbm(s * 0.42 + 3.0, c * 0.95, seed, 4) - cover) / 0.13)
    crowd = _eased((fbm(s * 1.9 + 11.0, c * 5.5 + 2.0, seed + 1, 4, 0.55) - 0.42) / 0.20)
    lumps = 0.45 + 1.1 * fbm(s * 7.0 + 2.0, c * 21.0, seed + 5, 4, 0.55)
    thread = 0.5 * fbm(s * 0.5, c * 62.0 + 5.0, seed + 2, 3, 0.6) + 0.5 * fbm(s * 0.5 + 7.0, c * 19.0, seed + 3, 3, 0.55)
    tuft, born = patch * crowd * lumps, patch * crowd * _eased((thread - 0.47) / 0.10)
    # The wind a streak falls through is not quite the wind it came from.
    push = 0.6 * ((fbm(s * 0.5 + 21.0, c * 0.7 + 4.0, seed + 4, 3) - 0.5) * 2.0 + 0.9 * (fbm(s * 1.7 + 5.0, c * 2.4 + 9.0, seed + 6, 3) - 0.5) * 2.0) * ds / dc
    cells = np.arange(nc, dtype=np.float32)
    keep_long, keep_short, keep_tuft = math.exp(-ds / trail), math.exp(-ds / (0.3 * trail)), math.exp(-ds / 0.10)
    tail, stub, heap = (np.zeros(nc, dtype=np.float32) for _ in range(3))
    layer = np.empty((ns, nc), dtype=np.float32)
    for i in range(ns):
        tail = np.interp(cells - push[i], cells, tail).astype(np.float32)
        tail += 0.015 * (np.roll(tail, 1) + np.roll(tail, -1) - 2.0 * tail)
        tail = keep_long * tail + (1.0 - keep_long) * born[i]
        stub = np.interp(cells - push[i], cells, stub).astype(np.float32)
        stub = keep_short * stub + (1.0 - keep_short) * born[i]
        heap = keep_tuft * heap + (1.0 - keep_tuft) * tuft[i]
        layer[i] = 2.4 * tail + 0.9 * stub + 1.3 * heap
    return layer, (along[0], ds), (across[0], dc)


def high_cloud(width, height, horizon, tall, seed=8, wind=-46.0, thick=0.40, reach=(5.0, 8.5)):
    """Thin high cloud as it shows from far underneath: how deep in ice
    each line of sight is (height x width, rows from the bottom). The
    camera's picture is `tall` high at a distance of one (the tangent of
    half its angle of view) and has the horizon `horizon` of the way up.

    The cloud is a level layer at one height (`ice_layer`), and the
    picture shows it where each line of sight goes through it. So it runs
    away towards the horizon as a ceiling does: what is far off is small
    and flat, and streaks lying side by side along the `wind` (degrees
    round from straight ahead) draw together towards one point on the
    horizon. Bands painted on the sky as on a wall are stripes, and do
    not read as cloud at all."""
    v, u = np.meshgrid(np.linspace(0.0, 1.0, height, dtype=np.float32), np.linspace(-width / height, width / height, width, dtype=np.float32), indexing="ij")
    pitch = math.atan(tall * (1.0 - 2.0 * horizon))
    across_view, up_view = tall * u, tall * (2.0 * v - 1.0)
    forward, rise = math.cos(pitch) - up_view * math.sin(pitch), math.sin(pitch) + up_view * math.cos(pitch)
    above = rise > 1e-3
    rise = np.where(above, rise, 1.0)
    # Where each line of sight meets the layer, in heights of the layer.
    x, y = across_view / rise, forward / rise
    slant = np.sqrt(across_view * across_view + forward * forward + rise * rise) / rise
    turn = math.radians(wind)
    s, c = x * math.sin(turn) + y * math.cos(turn), x * math.cos(turn) - y * math.sin(turn)
    # (The streaks do not run ruler straight.)
    c = c + 0.40 * (fbm(s * 0.30 + 1.0, c * 0.30 + 6.0, seed + 7, 3) - 0.5)
    layer, (s0, ds), (c0, dc) = ice_layer(seed)

    # The map, and the map blurred more and more across the wind: far
    # off, one pixel covers many threads, and reading one of them there
    # would be picking at random.
    levels = [layer]
    for k in range(5):
        r, soft = 2 ** k, layer
        for _ in range(3):
            sums = np.cumsum(np.pad(soft, ((0, 0), (r + 1, r)), mode="edge"), axis=1, dtype=np.float64)
            soft = ((sums[:, 2 * r + 1:] - sums[:, :-2 * r - 1]) / (2 * r + 1)).astype(np.float32)
        levels.append(soft)
    rows, columns = np.clip((s - s0) / ds, 0.0, layer.shape[0] - 1.001), np.clip((c - c0) / dc, 0.0, layer.shape[1] - 1.001)
    i, j = rows.astype(np.int64), columns.astype(np.int64)
    a, b = rows - i, columns - j

    def read(picture):
        return (picture[i, j] * (1 - b) + picture[i, j + 1] * b) * (1 - a) + (picture[i + 1, j] * (1 - b) + picture[i + 1, j + 1] * b) * a

    # (How many columns one pixel covers there; and distance softens
    # whatever is left, as air does.)
    step = tall * 2.0 / height
    covers = np.maximum(abs(math.cos(turn)) * step / rise, abs(math.sin(turn)) * step * y * y) / dc
    level = np.clip(np.log2(np.maximum(covers, 1.0)) + 1.5 * np.log2(np.maximum(y / 4.0, 1.0)), 0.0, len(levels) - 1.001)
    whole = level.astype(np.int64)
    part = level - whole
    ice = np.zeros((height, width), dtype=np.float32)
    for n, picture in enumerate(levels):
        weight = np.where(whole == n, 1.0 - part, 0.0) + np.where(whole + 1 == n, part, 0.0)
        if weight.any():
            ice += weight * read(picture)
    # A breath of veil round the streaks.
    ice += 0.10 * read(levels[4])
    # The layer is a patch overhead, not a lid on the world: it gives out
    # towards the horizon. Seen at a slant there is more of it to look
    # through.
    return thick * ice * (1.0 - _eased((y - reach[0]) / (reach[1] - reach[0]))) * np.sqrt(slant) * above


def dusk_sky(width, height, horizon=0.35, seed=5, lens=50.0):
    """The sky half an hour after sunset, looking away from where the sun
    went down, as a picture (height x width x 3, rows from the bottom,
    linear light) to put behind clouds: orange along the horizon, through
    rose and lilac to blue overhead; brighter towards the left, where the
    sun is; wisps of high cloud still in the light; a thin moon on that
    side; and the first stars. `horizon` is how far up the picture it
    lies, and `lens` the camera's, which says how the high cloud recedes."""
    from kit import srgb
    rng = np.random.default_rng(seed)
    aspect = width / height
    v, u = np.meshgrid(np.linspace(0.0, 1.0, height, dtype=np.float32), np.linspace(-aspect, aspect, width, dtype=np.float32), indexing="ij")
    up = (v - horizon) / (1.0 - horizon)
    stops = [(-0.6, "#b98aa8"), (-0.05, "#f2a58c"), (0.0, "#ffb27a"), (0.10, "#ff9f8f"), (0.26, "#ee98b6"), (0.46, "#b497dc"), (0.70, "#7a8ee0"), (1.0, "#4a63c4")]
    sky = np.zeros((height, width, 3), dtype=np.float32)
    for (a, low), (b, high) in zip(stops, stops[1:]):
        t = np.clip((up - a) / (b - a), 0.0, 1.0)[..., None]
        t = t * t * (3.0 - 2.0 * t)
        if a == stops[0][0]:
            sky += np.array(srgb(low), dtype=np.float32)
        sky += t * (np.array(srgb(high), dtype=np.float32) - np.array(srgb(low), dtype=np.float32))
    # Where the sun went down: off to the left, under the horizon.
    glow = np.exp(-(((u + 0.75 * aspect) / (0.9 * aspect)) ** 2 + (up / 0.22) ** 2))[..., None]
    sky += glow * np.array([0.55, 0.30, 0.10], dtype=np.float32)
    # A thin new moon, low on the side the sun went down, its lit edge
    # towards it.
    mx, my, r = -0.40 * aspect, horizon + 0.66 * (1.0 - horizon), 0.026
    dx, dy = u - mx, (v - my) * 2.0
    # High cloud, still in the light the clouds below are losing: wisps
    # of ice, the colour of their lit sides. (Kept clear of the moon.)
    depth = high_cloud(width, height, horizon, 18.0 * height / width / lens, seed + 3) * _eased((np.sqrt(dx * dx + dy * dy) - 0.10) / 0.40)
    hides = 0.95 * (1.0 - np.exp(-depth))
    # Thin, it is the paler; and all of it warmer on the sun's side.
    thin = np.exp(-1.2 * depth)[..., None]
    wisp = thin * np.array(srgb("#ffd9d2"), dtype=np.float32) + (1.0 - thin) * np.array(srgb("#ffc6c2"), dtype=np.float32)
    wisp = wisp * (1.0 - _eased(0.5 - 0.5 * u / aspect)[..., None] * (1.0 - np.array([1.06, 0.93, 0.80], dtype=np.float32)))
    sky += hides[..., None] * (wisp - sky)
    # The first stars, where the sky is darkest and nothing is in the way.
    for _ in range(46):
        x, y = rng.uniform(0.02, 0.98) * (width - 1), rng.uniform(horizon + 0.62 * (1.0 - horizon), 0.995) * (height - 1)
        strength = 0.10 * (1.0 - rng.random()) ** -0.7 * ((y / height - horizon) / (1.0 - horizon)) ** 3
        x0, y0 = int(x), int(y)
        for sy, sx, share in ((0, 0, (1 - (x - x0)) * (1 - (y - y0))), (0, 1, (x - x0) * (1 - (y - y0))), (1, 0, (1 - (x - x0)) * (y - y0)), (1, 1, (x - x0) * (y - y0))):
            row, column = min(y0 + sy, height - 1), min(x0 + sx, width - 1)
            sky[row, column] += min(strength, 1.6) * share * (1.0 - hides[row, column])
    disc = np.clip((r - np.sqrt(dx * dx + dy * dy)) * height / 2.0 + 0.5, 0.0, 1.0)
    bite = np.clip((r * 1.02 - np.sqrt((dx - 0.27 * r) ** 2 + (dy - 0.16 * r) ** 2)) * height / 2.0 + 0.5, 0.0, 1.0)
    sky += (disc * (1.0 - bite))[..., None] * np.array([1.7, 1.6, 1.4], dtype=np.float32)
    return sky
