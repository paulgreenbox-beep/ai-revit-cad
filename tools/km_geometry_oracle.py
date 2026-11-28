"""Independent arithmetic audit of an actual ai-revit-direct joint bundle.

Frozen interface: --run FOLDER --output NEW_JSON. Python standard library only.
Inputs are Native9 authority, joint-index world-metre triangle DTOs, and the
scene manifest. No production geometry routine, expected mesh, or executable is
loaded. PASS is numerical triangle/recipe consistency, never engineering,
contact, weld, load-path, exact-BRep, GUI, or physical-mass acceptance.
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
from datetime import datetime, timezone
import hashlib
import json
import math
from pathlib import Path
import sys


TOL = {"coordinate_m": 2e-8, "plane_m": 2e-8,
       "area_absolute_m2": 2e-10, "volume_absolute_m3": 2e-10,
       "relative": 2e-7, "axes": 2e-9, "triangle_area_min_m2": 1e-16}
CONTACT_TRIANGLE_PAIR_BUDGET = 1_000_000
CONTACT_PATCH_PAIR_BUDGET = 1_000_000
CLIP_EPSILON_M2 = 1e-12


def add(a, b): return [x + y for x, y in zip(a, b)]
def sub(a, b): return [x - y for x, y in zip(a, b)]
def mul(a, k): return [x * k for x in a]
def dot(a, b): return math.fsum(x * y for x, y in zip(a, b))
def cross(a, b): return [a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]]
def length(a): return math.sqrt(dot(a, a))


def unit(a):
    n = length(a)
    if not math.isfinite(n) or n <= 1e-14:
        raise ValueError("nonfinite/zero direction")
    return mul(a, 1/n)


def vec(a):
    if isinstance(a, dict):
        a = [a[k] for k in ("x", "y", "z")]
    if len(a) != 3 or not all(isinstance(x, (int, float)) and math.isfinite(x) for x in a):
        raise ValueError("expected finite 3-vector")
    return list(a)


def close(a, b, absolute, relative=0):
    return math.isfinite(a) and math.isfinite(b) and abs(a-b) <= absolute + relative*abs(b)


def vector_close(a, b, tolerance=None):
    return max(abs(x-y) for x, y in zip(a, b)) <= (TOL["coordinate_m"] if tolerance is None else tolerance)


def unique_object(pairs):
    answer = {}
    for key, value in pairs:
        if key in answer:
            raise ValueError("duplicate JSON key: " + key)
        answer[key] = value
    return answer


def read_json(path):
    def finite_float(text):
        value = float(text)
        if not math.isfinite(value):
            raise ValueError("nonfinite JSON number " + text)
        return value
    return json.loads(path.read_text(encoding="utf-8-sig"), object_pairs_hook=unique_object,
                      parse_float=finite_float,
                      parse_constant=lambda x: (_ for _ in ()).throw(ValueError("nonfinite JSON " + x)))


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def record(checks, name, passed, **arithmetic):
    checks.append({"name": name, "passed": bool(passed), **arithmetic})


def bound_vertices(vertices):
    return {"min": [min(p[k] for p in vertices) for k in range(3)],
            "max": [max(p[k] for p in vertices) for k in range(3)]}


def bounds_check(checks, name, actual, expected):
    record(checks, name, all(vector_close(vec(actual[k]), vec(expected[k])) for k in ("min", "max")),
           observed=actual, independently_computed=expected)


def mesh_audit(body, origin, checks):
    vertices = [vec(p) for p in body["vertices_m"]]
    triangles = body["triangles"]
    if not vertices or not triangles:
        raise ValueError("empty physical body")
    record(checks, "geometry_status", body["geometry_status"] == "CONSTRUCTED_TRIANGLE_MESH")
    edges = defaultdict(list)
    area_vectors = []
    volumes = []
    min_area = math.inf
    used = set()
    for ti, tri in enumerate(triangles):
        if len(tri) != 3 or len(set(tri)) != 3 or any(type(i) is not int or i < 0 or i >= len(vertices) for i in tri):
            raise ValueError("invalid triangle indices at " + str(ti))
        used.update(tri)
        a, b, c = (vertices[i] for i in tri)
        av = mul(cross(sub(b, a), sub(c, a)), .5)
        min_area = min(min_area, length(av))
        area_vectors.append(av)
        volumes.append(dot(sub(a, origin), cross(sub(b, origin), sub(c, origin)))/6)
        for i, j in zip(tri, tri[1:] + tri[:1]):
            edges[tuple(sorted((i, j)))].append(1 if i < j else -1)
    bad_edges = [{"edge": list(edge), "incidence": len(signs), "directed_sum": sum(signs)}
                 for edge, signs in edges.items() if len(signs) != 2 or sum(signs) != 0]
    adjacency = defaultdict(set)
    for i, j in edges:
        adjacency[i].add(j)
        adjacency[j].add(i)
    pending, seen = [next(iter(used))], set()
    while pending:
        node = pending.pop()
        if node not in seen:
            seen.add(node)
            pending.extend(adjacency[node] - seen)
    record(checks, "closed_oriented_edge_incidence_two", not bad_edges,
           edge_count=len(edges), bad_edges=bad_edges[:24], bad_edge_count=len(bad_edges))
    record(checks, "one_connected_surface_and_all_vertices_used", seen == used == set(range(len(vertices))),
           vertex_count=len(vertices), used_vertex_count=len(used), connected_vertex_count=len(seen))
    record(checks, "positive_nondegenerate_triangle_areas", min_area > TOL["triangle_area_min_m2"],
           minimum_triangle_area_m2=min_area)
    volume = math.fsum(volumes)
    record(checks, "positive_oriented_volume", volume > TOL["volume_absolute_m3"],
           signed_volume_m3=volume, integration_origin_world_m=origin,
           formula="sum dot(a-origin,cross(b-origin,c-origin))/6")
    closure = [math.fsum(v[k] for v in area_vectors) for k in range(3)]
    total_area = math.fsum(length(v) for v in area_vectors)
    record(checks, "surface_area_vector_closure", length(closure) <= TOL["area_absolute_m2"] + TOL["relative"]*total_area,
           summed_oriented_area_vector_m2=closure, surface_area_m2=total_area)
    bounds_check(checks, "snapshot_bounds_equal_actual_vertices", body["bounds_m"], bound_vertices(vertices))
    return {"vertices": vertices, "triangles": triangles, "area_vectors": area_vectors,
            "volume": volume, "total_area": total_area}


def frame(generated, reference):
    member = generated["members"][reference["member"]["member_id"]]
    if reference["member"]["building_id"] != generated["id"]:
        raise ValueError("cross-building frame")
    a = vec(generated["nodes"][member["start"]]["position_m"])
    b = vec(generated["nodes"][member["end"]]["position_m"])
    delta = sub(b, a)
    e = unit(delta)
    y = vec(member["local_y_reference"])
    v = unit(sub(y, mul(e, dot(y, e))))
    u = unit(cross(v, e))
    return {"a": a, "b": b, "origin": a if reference["end"] == "START" else b,
            "u": u, "v": v, "e": e, "length": length(delta), "member": member}


def to_world(f, p):
    return [math.fsum(f[axis][k]*p[i] for i, axis in enumerate(("u", "v", "e"))) for k in range(3)]


def end_plane(generated, member_frame, preparation, end, clearance_override=None, reverse=False):
    if preparation is None:
        return {"n": member_frame["e"], "p": member_frame["a"] if end == "START" else member_frame["b"],
                "denominator": 1., "centre_station_m": 0. if end == "START" else member_frame["length"],
                "slope_u": 0., "slope_v": 0., "clearance_m": 0., "plane_effective_offset":
                dot(member_frame["e"], member_frame["a"] if end == "START" else member_frame["b"])}
    recipe = preparation["plane"]
    anchor = frame(generated, recipe["frame"]["anchor"])
    p = add(anchor["origin"], to_world(anchor, mul(vec(recipe["point_mm"]), .001)))
    n = unit(to_world(anchor, vec(recipe["normal"])))
    if reverse:
        n = mul(n, -1)
    ne = dot(n, member_frame["e"])
    if abs(ne) < 1e-6:
        raise ValueError("nontransverse cut plane")
    c = preparation["clearance_mm"]*.001 if clearance_override is None else clearance_override
    if c < 0 or not math.isfinite(c):
        raise ValueError("negative/nonfinite clearance")
    sign = 1 if end == "START" else -1
    station = dot(n, sub(p, member_frame["a"]))/ne + sign*c/abs(ne)
    return {"n": n, "p": p, "denominator": ne, "centre_station_m": station,
            "slope_u": -dot(n, member_frame["u"])/ne,
            "slope_v": -dot(n, member_frame["v"])/ne, "clearance_m": c,
            "plane_effective_offset": dot(n, p) + sign*math.copysign(c, ne)}


def cap_audit(mesh, normal, offset, expected_area, expected_centroid, outward, checks, name):
    selected = []
    vectors, weighted = [], []
    for ti, tri in enumerate(mesh["triangles"]):
        ps = [mesh["vertices"][i] for i in tri]
        if all(abs(dot(normal, p)-offset) <= TOL["plane_m"] for p in ps):
            selected.append(ti)
            av = mesh["area_vectors"][ti]
            area = length(av)
            vectors.append(av)
            weighted.append(mul([math.fsum(p[k] for p in ps)/3 for k in range(3)], area))
    area = math.fsum(length(v) for v in vectors)
    centroid = [math.fsum(v[k] for v in weighted)/area for k in range(3)] if area else None
    sum_vector = [math.fsum(v[k] for v in vectors) for k in range(3)]
    record(checks, name + "_area", close(area, expected_area, TOL["area_absolute_m2"], TOL["relative"]),
           measured_area_m2=area, expected_area_m2=expected_area, triangle_indices=selected,
           formula="cross_section_area/abs(dot(unit_plane_normal,axis))")
    record(checks, name + "_centroid", centroid is not None and vector_close(centroid, expected_centroid),
           measured_centroid_world_m=centroid, expected_centroid_world_m=expected_centroid)
    expected_vector = mul(outward, expected_area)
    record(checks, name + "_outward_orientation", vector_close(sum_vector, expected_vector,
           TOL["area_absolute_m2"] + TOL["relative"]*expected_area),
           measured_oriented_area_vector_m2=sum_vector, expected_oriented_area_vector_m2=expected_vector)
    return selected


def transformed_vertex(p, transform):
    point = [x*s for x, s in zip(vec(p), vec(transform["scale"]))]
    q = transform["rotation"]
    u, w = vec(q), q["w"]
    if not math.isfinite(w) or not close(dot(u, u) + w*w, 1., TOL["axes"]):
        raise ValueError("scene transform quaternion is not finite unit")
    uv = cross(u, point)
    return add(add(point, add(mul(uv, 2*w), mul(cross(u, uv), 2))), vec(transform["translation"]))


def scene_audit(mesh, body, key, is_member, manifest, generated, checks):
    matches = []
    for object_id, binding in manifest["source"]["objects"].items():
        source = binding["source"]
        match = (source.get("domain") == "structural" and source.get("kind") == "member" and source.get("semantic_id") == key) if is_member else (source.get("domain") == "joint_component" and source.get("component_id") == key)
        if match:
            matches.append((str(object_id), binding))
    record(checks, "exactly_one_scene_source_binding", len(matches) == 1, object_ids=[x[0] for x in matches])
    if len(matches) != 1:
        return
    object_id, binding = matches[0]
    geometries = [g for g in manifest["geometry"] if str(g["object_id"]) == object_id]
    record(checks, "exactly_one_scene_geometry", len(geometries) == 1)
    if len(geometries) != 1:
        return
    geometry = geometries[0]
    observed = [[transformed_vertex(p, geometry["transform"]) for p in tri] for tri in geometry["local_triangles"]]
    expected = [[mesh["vertices"][i] for i in tri] for tri in mesh["triangles"]]
    maximum_error = max((max(abs(x-y) for x, y in zip(a, b)) for ot, et in zip(observed, expected) for a, b in zip(ot, et)), default=0.)
    record(checks, "scene_world_triangle_coordinates_equal_snapshot", len(observed) == len(expected) and maximum_error <= TOL["coordinate_m"] and all(len(t) == 3 for t in observed),
           scene_triangle_count=len(observed), snapshot_triangle_count=len(expected), maximum_coordinate_error_m=maximum_error)
    record(checks, "scene_triangle_count_metadata", int(binding["triangle_count"]) == int(geometry["triangle_count"]) == len(expected))
    record(checks, "scene_source_building", binding["source"]["building_id"] == generated["id"])
    bounds_check(checks, "scene_source_bounds_equal_snapshot_vertices", binding["world_bounds"], bound_vertices(mesh["vertices"]))
    bounds_check(checks, "scene_geometry_bounds_equal_snapshot_vertices", geometry["world_bounds"], bound_vertices(mesh["vertices"]))
    expected_joints = set(map(str, body["provenance"]["joint_ids"]))
    bound_joints = {str(s["joint_id"]) for s in binding["related_sources"] if s.get("domain") == "joint"}
    record(checks, "scene_joint_provenance", expected_joints <= bound_joints if is_member else key.split("/")[0] in expected_joints,
           body_joint_ids=sorted(expected_joints), scene_related_joint_ids=sorted(bound_joints))


def audit_member(item, generated, profiles, preparations, manifest):
    member_id = item["member"]["member_id"]
    result = {"kind": "prepared_member", "id": member_id, "checks": []}
    checks = result["checks"]
    f = frame(generated, {"member": item["member"], "end": "START"})
    member = f["member"]
    profile = profiles[member["profile_id"]]
    record(checks, "profile_has_explicit_geometry_admission", bool(profile.get("physical_admission")) and profile["physical_admission"]["shape"] == "IDEALIZED_I_WITHOUT_FILLETS" and profile["physical_admission"]["scope"] == "GEOMETRY_ONLY")
    visual = profile["visualization"]
    b, h, tw, tf = (visual[k] for k in ("width_m", "depth_m", "web_thickness_m", "flange_thickness_m"))
    if not (b > tw > 0 and h > 2*tf > 0):
        raise ValueError("invalid idealized I dimensions")
    area = 2*b*tf + (h-2*tf)*tw
    # Centroid is (0,0); integral of either transverse coordinate is zero.
    # Therefore integration of the affine retained length is area * centre length.
    planes, ranges = {}, {}
    for end in ("START", "END"):
        recipes = preparations.get((member_id, end), [])
        distinct = {json.dumps(p, sort_keys=True) for p in recipes}
        record(checks, end.lower() + "_preparation_has_no_conflict", len(distinct) <= 1, recipe_count=len(recipes))
        p = recipes[0] if recipes else None
        plane = end_plane(generated, f, p, end)
        planes[end] = plane
        t0, su, sv = (plane[k] for k in ("centre_station_m", "slope_u", "slope_v"))
        spread = abs(su)*b/2 + abs(sv)*h/2
        ranges[end] = [t0-spread, t0+spread]
        if p is not None:
            zero = end_plane(generated, f, p, end, clearance_override=0.)
            one = end_plane(generated, f, p, end, clearance_override=.001)
            reversed_current = end_plane(generated, f, p, end, reverse=True)
            reversed_one = end_plane(generated, f, p, end, clearance_override=.001, reverse=True)
            sign = 1 if end == "START" else -1
            expected_delta = sign*.001/abs(plane["denominator"])
            record(checks, end.lower() + "_zero_and_one_mm_clearance_formula",
                   close(one["centre_station_m"]-zero["centre_station_m"], expected_delta, 1e-12) and
                   close(t0-zero["centre_station_m"], sign*plane["clearance_m"]/abs(plane["denominator"]), 1e-12),
                   source_clearance_mm=p["clearance_mm"], zero_clearance_centre_station_m=zero["centre_station_m"],
                   one_mm_clearance_centre_station_m=one["centre_station_m"], expected_one_mm_delta_m=expected_delta,
                   current_centre_station_m=t0, formula="t(c)=t(0)+end_sign*c/abs(n dot e)")
            record(checks, end.lower() + "_normal_reversal_invariance",
                   all(close(plane[k], reversed_current[k], 1e-12) and close(one[k], reversed_one[k], 1e-12) for k in ("centre_station_m", "slope_u", "slope_v")),
                   current_normal=plane["n"], reversed_normal=reversed_current["n"],
                   current_centre_station_m=t0, reversed_centre_station_m=reversed_current["centre_station_m"],
                   synthetic_one_mm_reversed_station_m=reversed_one["centre_station_m"],
                   scope="Arithmetic invariance only; a separately generated reversed run supplies runtime evidence")
    start, end = planes["START"], planes["END"]
    centre_length = end["centre_station_m"]-start["centre_station_m"]
    minimum_length = centre_length - abs(end["slope_u"]-start["slope_u"])*b/2 - abs(end["slope_v"]-start["slope_v"])*h/2
    record(checks, "positive_affine_span_over_entire_I_section", minimum_length > 0, minimum_span_m=minimum_length)
    start_p = preparations.get((member_id, "START"), [])
    end_p = preparations.get((member_id, "END"), [])
    blank = [-(start_p[0]["overrun_mm"]*.001 if start_p else 0), f["length"] + (end_p[0]["overrun_mm"]*.001 if end_p else 0)]
    record(checks, "all_affine_cut_stations_inside_explicit_blank", all(blank[0]-TOL["coordinate_m"] <= t <= blank[1]+TOL["coordinate_m"] for r in ranges.values() for t in r),
           blank_station_bounds_m=blank, independently_computed_end_station_ranges_m=ranges)
    mesh = mesh_audit(item["body"], f["a"], checks)
    expected_volume = area*centre_length
    record(checks, "independent_I_area_affine_length_volume", close(mesh["volume"], expected_volume, TOL["volume_absolute_m3"], TOL["relative"]),
           profile_dimensions_m={"b": b, "h": h, "tw": tw, "tf": tf},
           cross_section_area_m2=area, centre_retained_length_m=centre_length,
           expected_volume_m3=expected_volume, measured_signed_volume_m3=mesh["volume"],
           formula="A=2*b*tf+(h-2*tf)*tw; V=A*(t_end(0,0)-t_start(0,0)); integral x dA=integral y dA=0")
    local = [[dot(sub(p, f["a"]), f[k]) for k in ("u", "v", "e")] for p in mesh["vertices"]]
    tol = TOL["coordinate_m"]
    in_profile = lambda x, y: abs(x) <= b/2+tol and abs(y) <= h/2+tol and (abs(y) >= h/2-tf-tol or abs(x) <= tw/2+tol)
    record(checks, "actual_vertices_inside_idealized_I_section", all(in_profile(x, y) for x, y, t in local))
    measured_extents = [[min(p[k] for p in local), max(p[k] for p in local)] for k in range(3)]
    record(checks, "actual_section_extents_equal_profile_dimensions", vector_close(measured_extents[0], [-b/2, b/2]) and vector_close(measured_extents[1], [-h/2, h/2]), measured_local_extents_m=measured_extents)
    record(checks, "actual_vertices_inside_explicit_blank", all(blank[0]-tol <= p[2] <= blank[1]+tol for p in local), blank_station_bounds_m=blank)
    plane_details = {}
    for label, plane in planes.items():
        effective = plane["plane_effective_offset"]
        ne = plane["denominator"]
        residuals = [(dot(plane["n"], p)-effective)/ne for p in mesh["vertices"]]
        inside = all(r >= -tol for r in residuals) if label == "START" else all(r <= tol for r in residuals)
        record(checks, label.lower() + "_actual_vertex_halfspace", inside, residual_axis_distance_range_m=[min(residuals), max(residuals)])
        outward = mul(plane["n"], (-1 if label == "START" else 1)*math.copysign(1., ne))
        cap_audit(mesh, plane["n"], effective, area/abs(ne), add(f["a"], mul(f["e"], plane["centre_station_m"])), outward, checks, label.lower() + "_cap")
        plane_details[label] = plane
    record(checks, "analytical_axis_length_matches_stable_endpoint_distance", close(member["length_m"], f["length"], 2e-9),
           start_node_id=member["start"], end_node_id=member["end"],
           analytical_start_world_m=f["a"], analytical_end_world_m=f["b"],
           declared_length_m=member["length_m"], endpoint_distance_m=f["length"],
           scope="Native authority endpoints and scene observation are compared; no earlier-run identity is inferred")
    scene_audit(mesh, item["body"], member_id, True, manifest, generated, checks)
    result["frame_world"] = {k: f[k] for k in ("a", "b", "u", "v", "e", "length")}
    result["independent_end_planes"] = plane_details
    return result


def polygon_area_centroid(polygon):
    twice = math.fsum(a[0]*b[1]-b[0]*a[1] for a, b in zip(polygon, polygon[1:]+polygon[:1]))
    if twice <= 0:
        raise ValueError("plate polygon must have positive oriented area")
    centroid = [math.fsum((a[k]+b[k])*(a[0]*b[1]-b[0]*a[1]) for a, b in zip(polygon, polygon[1:]+polygon[:1]))/(3*twice) for k in range(2)]
    return twice/2, centroid


def point_in_polygon(p, polygon, tolerance):
    inside = False
    for a, b in zip(polygon, polygon[1:]+polygon[:1]):
        edge = [b[0]-a[0], b[1]-a[1]]
        delta = [p[0]-a[0], p[1]-a[1]]
        side = edge[0]*delta[1]-edge[1]*delta[0]
        if abs(side) <= tolerance*math.hypot(*edge) and min(a[0], b[0])-tolerance <= p[0] <= max(a[0], b[0])+tolerance and min(a[1], b[1])-tolerance <= p[1] <= max(a[1], b[1])+tolerance:
            return True
        if (a[1] > p[1]) != (b[1] > p[1]) and p[0] < a[0]+(p[1]-a[1])*(b[0]-a[0])/(b[1]-a[1]):
            inside = not inside
    return inside


def audit_plate(component_id, body, component, generated, manifest):
    checks = []
    result = {"kind": component["kind"], "id": component_id, "checks": checks}
    prism = component["prism"]
    anchor = frame(generated, prism["frame"]["anchor"])
    axes_local = [vec(x) for x in prism.get("axes_local", [[1, 0, 0], [0, 1, 0], [0, 0, 1]])]
    axes = [to_world(anchor, x) for x in axes_local]
    determinant = dot(cross(axes[0], axes[1]), axes[2])
    record(checks, "finite_right_handed_orthonormal_prism_axes", all(close(dot(a, b), 1. if i == j else 0., TOL["axes"]) for i, a in enumerate(axes) for j, b in enumerate(axes)) and close(determinant, 1., TOL["axes"]), determinant=determinant, world_axes=axes)
    origin = add(anchor["origin"], to_world(anchor, mul(vec(prism["origin_mm"]), .001)))
    polygon = [[x*.001 for x in p] for p in prism["polygon_mm"]]
    area, centroid = polygon_area_centroid(polygon)
    thickness = prism["thickness_mm"]*.001
    if thickness <= 0:
        raise ValueError("nonpositive plate thickness")
    mesh = mesh_audit(body, origin, checks)
    expected_volume = area*thickness
    record(checks, "independent_shoelace_area_times_thickness_volume", close(mesh["volume"], expected_volume, TOL["volume_absolute_m3"], TOL["relative"]),
           polygon_area_m2=area, thickness_m=thickness, expected_volume_m3=expected_volume,
           measured_signed_volume_m3=mesh["volume"], formula="A=sum(x_i*y_next-x_next*y_i)/2; V=A*thickness")
    local = [[dot(sub(p, origin), axis) for axis in axes] for p in mesh["vertices"]]
    record(checks, "actual_vertices_in_extrusion_halfspaces", all(-TOL["plane_m"] <= p[2] <= thickness+TOL["plane_m"] for p in local),
           local_extrusion_range_m=[min(p[2] for p in local), max(p[2] for p in local)])
    record(checks, "actual_vertices_in_polygon", all(point_in_polygon(p[:2], polygon, TOL["coordinate_m"]) for p in local))
    edge_residuals = []
    for a, b in zip(polygon, polygon[1:]+polygon[:1]):
        edge = sub(b, a)
        norm = math.hypot(*edge)
        if norm <= 1e-14:
            raise ValueError("zero plate polygon edge")
        edge_residuals.append([((b[0]-a[0])*(p[1]-a[1])-(b[1]-a[1])*(p[0]-a[0]))/norm for p in local])
    convex = all(all(((b[0]-a[0])*(p[1]-a[1])-(b[1]-a[1])*(p[0]-a[0])) >= -1e-12 for p in polygon) for a, b in zip(polygon, polygon[1:]+polygon[:1]))
    if convex:
        record(checks, "actual_vertices_in_all_convex_polygon_halfspaces", all(min(rs) >= -TOL["plane_m"] for rs in edge_residuals), minimum_signed_edge_distances_m=[min(rs) for rs in edge_residuals])
    result["polygon_convex"] = convex
    for index, distance in ((0, 0.), (1, thickness)):
        centre = add(add(origin, add(mul(axes[0], centroid[0]), mul(axes[1], centroid[1]))), mul(axes[2], distance))
        cap_audit(mesh, axes[2], dot(axes[2], origin)+distance, area, centre, mul(axes[2], -1 if index == 0 else 1), checks, "plate_cap_" + str(index))
    # Verify all authored polygon corners occur on both extrusion planes,
    # independent of triangulation or vertex ordering.
    corner_errors = []
    for p in polygon:
        for z in (0., thickness):
            corner_errors.append(min(length(sub(q, [p[0], p[1], z])) for q in local))
    record(checks, "all_authored_polygon_extrusion_corners_present", max(corner_errors) <= TOL["coordinate_m"], maximum_corner_distance_m=max(corner_errors))
    scene_audit(mesh, body, component_id, False, manifest, generated, checks)
    result["independent_transform"] = {"origin_world_m": origin, "axes_world": axes, "polygon_m": polygon, "thickness_m": thickness}
    return result


def audit_cap_contacts(joints, generated, snapshot):
    """Measure prepared member cap contacts in the current component frame.

    A declaration provides the pair to inspect, never proof of contact. The
    observed cap normal and projected coordinates come from actual triangles.
    A current preparation plane parallel to the component normal identifies a
    generic cap candidate, regardless of member role. Named restricted template
    cap pairs remain mandatory even if a stale binding makes their normals
    nonparallel. Column side faces remain outside this cap-only check.
    """
    reports = []
    members = {item["member"]["member_id"]: item["body"] for item in snapshot["prepared_members"]}
    for joint_id, joint in joints.items():
        definition = joint["definition"]
        cap_count = 0
        for contact_index, contact in enumerate(definition["contacts"]):
            endpoints = [contact["from"], contact["to"]]
            member_ends = [e for e in endpoints if e["kind"] == "MEMBER"]
            component_ends = [e for e in endpoints if e["kind"] == "COMPONENT"]
            if len(member_ends) != 1 or len(component_ends) != 1:
                continue
            member_id = member_ends[0]["member"]["member_id"]
            component_key = component_ends[0]["key"]
            component_id = str(joint_id) + "/" + component_key
            member = generated["members"][member_id]
            role = member["role"]
            report = {"joint_id": str(joint_id), "family": definition["family"],
                      "contact_index": contact_index, "member_id": member_id,
                      "member_role": role, "component_id": component_id,
                      "engineering_approval": False, "cap_contact_checked": False, "checks": []}
            reports.append(report)
            checks = report["checks"]
            try:
                component = definition["parameters"]["components"][component_key]
                prism = component["prism"]
                pf = frame(generated, prism["frame"]["anchor"])
                axes = [to_world(pf, vec(a)) for a in prism.get("axes_local", [[1, 0, 0], [0, 1, 0], [0, 0, 1]])]
                origin = add(pf["origin"], to_world(pf, mul(vec(prism["origin_mm"]), .001)))
                n = unit(axes[2])
                polygon = [[x*.001 for x in p] for p in prism["polygon_mm"]]
                thickness = prism["thickness_mm"]*.001
                candidates = [p for p in definition["preparations"] if p["target"]["member"]["member_id"] == member_id]
                mf = frame(generated, {"member": member_ends[0]["member"], "end": "START"})
                candidate_planes = [(p, end_plane(generated, mf, p, p["target"]["end"])) for p in candidates]
                parallel = [(p, plane) for p, plane in candidate_planes if abs(dot(plane["n"], n)) >= 1.-TOL["axes"]]
                required_template_cap = (definition["family"], role, component_key) in {
                    ("KM05", "BRACE", "km05_gusset"),
                    ("KM07", "RAFTER", "km07_eave_plate"),
                    ("KM08", "RAFTER", "km08_ridge_plate"),
                    ("KM08", "PURLIN", "km08_purlin_end_plate"),
                }
                report["cap_candidate_selection"] = {
                    "method": "Current preparation normal parallel to current component N; named template cap pairs remain mandatory",
                    "preparation_count": len(candidates), "parallel_preparation_count": len(parallel),
                    "required_restricted_template_cap": required_template_cap,
                }
                if not parallel and not required_template_cap:
                    report["status"] = "SIDE_CONTACT_NOT_COVERED_BY_CAP_ORACLE" if role == "COLUMN" else "PAIR_NOT_IDENTIFIED_AS_PREPARED_CAP"
                    report["scope"] = "No parallel prepared end plane identifies a cap; independent contact-patch oracle covers declared surface overlap"
                    continue
                # A mandatory pair with a stale, nonparallel preparation still
                # reaches the actual-normal and full-coverage checks below.
                selected = parallel if parallel else candidate_planes
                report["cap_contact_checked"] = True
                cap_count += 1
                record(checks, "declared_cap_member_has_exactly_one_prepared_end", len(selected) == 1,
                       preparation_count=len(candidates), matching_end_plane_count=len(selected))
                if len(selected) != 1:
                    raise ValueError("cap contact does not identify exactly one prepared member end")
                preparation, plane = selected[0]
                body = members[member_id]
                vertices = [vec(v) for v in body["vertices_m"]]
                selected_triangles, cap_vertex_indices, area_vectors = [], set(), []
                for ti, tri in enumerate(body["triangles"]):
                    ps = [vertices[i] for i in tri]
                    if all(abs(dot(plane["n"], p)-plane["plane_effective_offset"]) <= TOL["plane_m"] for p in ps):
                        selected_triangles.append(ti)
                        cap_vertex_indices.update(tri)
                        area_vectors.append(mul(cross(sub(ps[1], ps[0]), sub(ps[2], ps[0])), .5))
                record(checks, "actual_triangulated_cap_exists", len(selected_triangles) >= 2 and len(cap_vertex_indices) >= 3,
                       cap_triangle_indices=selected_triangles, cap_vertex_count=len(cap_vertex_indices))
                if not area_vectors:
                    raise ValueError("actual cap triangles missing")
                measured_normal = unit([math.fsum(a[k] for a in area_vectors) for k in range(3)])
                alignment = abs(dot(measured_normal, n))
                record(checks, "actual_cap_normal_parallel_current_component_face", close(alignment, 1., TOL["axes"]),
                       observed_cap_normal_world=measured_normal, current_plate_normal_world=n,
                       absolute_normal_dot=alignment,
                       angular_difference_degrees=math.degrees(math.acos(max(-1., min(1., alignment)))))
                cap = [vertices[i] for i in sorted(cap_vertex_indices)]
                nominal_face_coordinate = dot(sub(plane["p"], origin), n)
                face = min((0., thickness), key=lambda f: abs(nominal_face_coordinate-f))
                nominal_distance = nominal_face_coordinate-face
                record(checks, "nominal_preparation_point_on_component_face", abs(nominal_distance) <= TOL["plane_m"],
                       nominal_plane_point_face_distance_m=nominal_distance, selected_plate_face_station_m=face)
                retained_axis = mul(mf["e"], 1 if preparation["target"]["end"] == "START" else -1)
                expected_signed_gap = math.copysign(plane["clearance_m"], dot(n, retained_axis))
                signed_distances = [dot(sub(p, origin), n)-face for p in cap]
                gap_error = max(abs(d-expected_signed_gap) for d in signed_distances)
                record(checks, "actual_cap_perpendicular_gap_equals_requested_clearance", gap_error <= TOL["plane_m"],
                       requested_perpendicular_clearance_m=plane["clearance_m"],
                       expected_signed_plate_normal_gap_m=expected_signed_gap,
                       observed_signed_distances_m=signed_distances,
                       observed_signed_distance_range_m=[min(signed_distances), max(signed_distances)],
                       observed_absolute_gap_range_m=[min(abs(d) for d in signed_distances), max(abs(d) for d in signed_distances)],
                       maximum_gap_error_m=gap_error,
                       formula="perpendicular gap = dot(plate_N, actual_cap_vertex - plate_face); source axial shift = clearance/abs(n dot e)")
                uv = [[dot(sub(p, origin), axis) for axis in axes[:2]] for p in cap]
                convex = all(all(((b[0]-a[0])*(p[1]-a[1])-(b[1]-a[1])*(p[0]-a[0])) >= -1e-12 for p in polygon) for a, b in zip(polygon, polygon[1:]+polygon[:1]))
                record(checks, "cap_coverage_plate_polygon_is_convex", convex,
                       scope="Convexity makes vertex halfspace coverage sufficient for every cap triangle")
                inside = [point_in_polygon(p, polygon, TOL["coordinate_m"]) for p in uv]
                record(checks, "full_actual_cap_vertex_coverage_by_current_plate_polygon", all(inside),
                       actual_cap_vertex_indices=sorted(cap_vertex_indices), actual_cap_vertices_world_m=cap,
                       actual_cap_vertices_plate_uv_m=uv, polygon_plate_uv_m=polygon,
                       inside_polygon_by_vertex=inside,
                       scope="All observed endcap vertices; convex template plate polygon gives full cap coverage, not weld/load-path adequacy")
                # Check measured component extrusion planes too. This keeps the
                # measured gap tied to the actual exported plate vertices.
                actual_plate = [vec(v) for v in snapshot["components"][component_id]["vertices_m"]]
                actual_stations = [dot(sub(p, origin), n) for p in actual_plate]
                record(checks, "actual_component_face_stations_match_authored_prism", close(min(actual_stations), 0., TOL["plane_m"]) and close(max(actual_stations), thickness, TOL["plane_m"]),
                       observed_extrusion_station_range_m=[min(actual_stations), max(actual_stations)],
                       authored_extrusion_station_range_m=[0., thickness])
                report["status"] = "PASS" if all(c["passed"] for c in checks) else "FAIL"
            except (KeyError, ValueError, TypeError, IndexError, ZeroDivisionError) as exc:
                record(checks, "cap_contact_parse_or_arithmetic", False, error=str(exc))
                report["status"] = "FAIL"
        expected_count = {"KM05": 1, "KM07": 1, "KM08": 2}.get(definition["family"])
        if definition["family"] == "KM08" and "km08_purlin_end_plate" in definition["parameters"]["components"]:
            expected_count = 3
        if expected_count is not None:
            reports.append({"joint_id": str(joint_id), "family": definition["family"], "member_id": None,
                            "status": "PASS" if cap_count == expected_count else "FAIL",
                            "checks": [{"name": "all_required_family_cap_contacts_checked", "passed": cap_count == expected_count,
                                        "expected_count": expected_count, "observed_count": cap_count}]})
    return reports


def signed_polygon_area(polygon):
    return .5*math.fsum(a[0]*b[1]-b[0]*a[1] for a, b in zip(polygon, polygon[1:]+polygon[:1]))


def convex_clip(subject, clipper):
    """Sutherland-Hodgman half-plane intersection, independent of winding."""
    if len(subject) < 3 or len(clipper) < 3:
        return []
    result = [list(p) for p in subject]
    clipper = list(clipper) if signed_polygon_area(clipper) > 0 else list(reversed(clipper))
    for a, b in zip(clipper, clipper[1:]+clipper[:1]):
        def side(p):
            return (b[0]-a[0])*(p[1]-a[1])-(b[1]-a[1])*(p[0]-a[0])
        before, result = result, []
        if not before:
            break
        previous, previous_side = before[-1], side(before[-1])
        for current in before:
            current_side = side(current)
            previous_inside = previous_side >= -CLIP_EPSILON_M2
            current_inside = current_side >= -CLIP_EPSILON_M2
            if previous_inside != current_inside:
                denominator = previous_side-current_side
                if abs(denominator) > 1e-30:
                    t = min(1., max(0., previous_side/denominator))
                    result.append([previous[k]+t*(current[k]-previous[k]) for k in range(2)])
            if current_inside:
                result.append(list(current))
            previous, previous_side = current, current_side
        unique = []
        for p in result:
            if not unique or math.hypot(*sub(p, unique[-1])) > 1e-12:
                unique.append(p)
        if len(unique) > 1 and math.hypot(*sub(unique[0], unique[-1])) <= 1e-12:
            unique.pop()
        result = unique
    return result if len(result) >= 3 else []


def endpoint_triangles(endpoint, joint_id, snapshot, manifest):
    if endpoint["kind"] == "COMPONENT":
        body = snapshot["components"][str(joint_id)+"/"+endpoint["key"]]
    elif endpoint["kind"] == "MEMBER":
        member_id = endpoint["member"]["member_id"]
        candidates = [p["body"] for p in snapshot["prepared_members"] if p["member"] == endpoint["member"]]
        if candidates:
            if len(candidates) != 1:
                raise ValueError("ambiguous prepared contact member")
            body = candidates[0]
        else:
            bindings = [key for key, b in manifest["source"]["objects"].items()
                        if b["source"].get("domain") == "structural" and b["source"].get("kind") == "member"
                        and b["source"].get("semantic_id") == member_id
                        and b["source"].get("building_id") == endpoint["member"]["building_id"]]
            geometry = [g for g in manifest["geometry"] if str(g["object_id"]) in set(map(str, bindings))]
            if len(bindings) != 1 or len(geometry) != 1:
                raise ValueError("declared contact member needs exactly one actual scene geometry")
            g = geometry[0]
            return [[transformed_vertex(p, g["transform"]) for p in tri] for tri in g["local_triangles"]]
    else:
        raise ValueError("unsupported declared contact endpoint")
    vertices = [vec(v) for v in body["vertices_m"]]
    return [[vertices[i] for i in tri] for tri in body["triangles"]]


def independent_triangle_patches(first, second):
    """Measure actual surface patch intersections; never call production code."""
    if len(first)*len(second) > CONTACT_TRIANGLE_PAIR_BUDGET:
        raise ValueError("fixed declared-contact triangle-pair budget exceeded")
    def prepare(triangles):
        answer = []
        for i, tri in enumerate(triangles):
            normal = unit(cross(sub(tri[1], tri[0]), sub(tri[2], tri[0])))
            answer.append((i, tri, normal))
        return answer
    patches = []
    opposed_count = coplanar_count = 0
    minimum_opposed_gap = None
    for ai, a, na in prepare(first):
        for bi, b, nb in prepare(second):
            if dot(na, nb) > -1. + TOL["axes"]:
                continue
            opposed_count += 1
            distances = [dot(na, sub(p, a[0])) for p in b]
            gap = min(abs(d) for d in distances) if min(distances)*max(distances) > 0 else 0.
            minimum_opposed_gap = gap if minimum_opposed_gap is None else min(gap, minimum_opposed_gap)
            if max(abs(d) for d in distances) > TOL["plane_m"]:
                continue
            coplanar_count += 1
            u = unit(sub(a[1], a[0]))
            v = unit(cross(na, u))
            project = lambda p: [dot(sub(p, a[0]), u), dot(sub(p, a[0]), v)]
            polygon = convex_clip([project(p) for p in a], [project(p) for p in b])
            area = abs(signed_polygon_area(polygon))
            if area > TOL["area_absolute_m2"]:
                world = [add(a[0], add(mul(u, p[0]), mul(v, p[1]))) for p in polygon]
                patches.append({"triangle_a": ai, "triangle_b": bi, "area_m2": area,
                                "origin_world_m": a[0], "normal_world": na,
                                "u_world": u, "v_world": v, "polygon_uv_m": polygon,
                                "polygon_world_m": world, "maximum_plane_distance_m": max(abs(d) for d in distances)})
    if len(patches)*(len(patches)-1)//2 > CONTACT_PATCH_PAIR_BUDGET:
        raise ValueError("fixed contact-patch disjointness budget exceeded")
    overlaps = []
    for i, a in enumerate(patches):
        for j in range(i):
            b = patches[j]
            if abs(dot(a["normal_world"], b["normal_world"])) < 1.-TOL["axes"]:
                continue
            if abs(dot(a["normal_world"], sub(b["origin_world_m"], a["origin_world_m"]))) > TOL["plane_m"]:
                continue
            projected_b = [[dot(sub(p, a["origin_world_m"]), a["u_world"]), dot(sub(p, a["origin_world_m"]), a["v_world"])] for p in b["polygon_world_m"]]
            area = abs(signed_polygon_area(convex_clip(a["polygon_uv_m"], projected_b)))
            if area > TOL["area_absolute_m2"]:
                overlaps.append({"patch_a": j, "patch_b": i, "overlap_area_m2": area})
    return {"method": "Opposed unit-normal actual triangles; plane tolerance; orthonormal 2D projection; Sutherland-Hodgman convex clipping; shoelace area; pairwise patch-interior disjointness",
            "triangle_pair_count": len(first)*len(second), "triangle_pair_budget": CONTACT_TRIANGLE_PAIR_BUDGET,
            "opposed_normal_pair_count": opposed_count, "coplanar_opposed_pair_count": coplanar_count,
            "minimum_opposed_face_plane_gap_m": minimum_opposed_gap,
            "positive_area_patch_count": len(patches), "area_m2": math.fsum(p["area_m2"] for p in patches),
            "patches_nonoverlapping": not overlaps, "overlapping_patches": overlaps,
            "patch_pair_budget": CONTACT_PATCH_PAIR_BUDGET, "patches": patches}


def analytical_column_side_area(member_ref, prism, generated, definition):
    """Integrate admitted I-profile outside-face strips against plate outline.

    This uses source dimensions and affine end stations, not production meshes
    or clash output. Normal-v faces have one full-width flange strip; normal-u
    faces have two flange-thickness strips.
    """
    f = frame(generated, {"member": member_ref, "end": "START"})
    profile = next(p for p in generated["profiles"] if p["id"] == f["member"]["profile_id"])
    visual = profile["visualization"]
    b, h, tf = (visual[k] for k in ("width_m", "depth_m", "flange_thickness_m"))
    pf = frame(generated, prism["frame"]["anchor"])
    axes = [to_world(pf, a) for a in prism.get("axes_local", [[1, 0, 0], [0, 1, 0], [0, 0, 1]])]
    origin = add(pf["origin"], to_world(pf, mul(prism["origin_mm"], .001)))
    n = unit(axes[2])
    polygon = [[x*.001 for x in p] for p in prism["polygon_mm"]]
    if abs(dot(n, f["u"])) >= 1.-TOL["axes"]:
        fixed_axis, half = "u", b/2
        intervals = [(-h/2, -h/2+tf), (h/2-tf, h/2)]
    elif abs(dot(n, f["v"])) >= 1.-TOL["axes"]:
        fixed_axis, half = "v", h/2
        intervals = [(-b/2, b/2)]
    else:
        raise ValueError("column analytical side area requires a plate parallel to a profile outer face")
    ps = {p["target"]["end"]: p for p in definition["preparations"] if p["target"]["member"] == member_ref}
    ends = {end: end_plane(generated, f, ps.get(end), end) for end in ("START", "END")}
    strips, matching_faces = [], []
    for sign in (-1, 1):
        centre = add(f["a"], mul(f[fixed_axis], sign*half))
        face_distance = dot(n, sub(centre, origin))
        if min(abs(face_distance-face) for face in (0., prism["thickness_mm"]*.001)) > TOL["plane_m"]:
            continue
        matching_faces.append(sign)
        for lower, upper in intervals:
            world = []
            for transverse, end in ((lower, "START"), (upper, "START"), (upper, "END"), (lower, "END")):
                x, y = (sign*half, transverse) if fixed_axis == "u" else (transverse, sign*half)
                plane = ends[end]
                t = plane["centre_station_m"]+plane["slope_u"]*x+plane["slope_v"]*y
                world.append(add(f["a"], add(mul(f["u"], x), add(mul(f["v"], y), mul(f["e"], t)))))
            uv = [[dot(sub(p, origin), axis) for axis in axes[:2]] for p in world]
            clipped = convex_clip(uv, polygon)
            strips.append({"profile_transverse_interval_m": [lower, upper], "side_sign": sign,
                           "source_strip_plate_uv_m": uv, "clipped_polygon_plate_uv_m": clipped,
                           "clipped_area_m2": abs(signed_polygon_area(clipped))})
    if len(matching_faces) != 1:
        raise ValueError("column contact must match exactly one source-profile outer face")
    return {"method": "Analytical I-profile side strips intersected with authored plate polygon; source affine endpoint stations",
            "fixed_profile_axis": fixed_axis, "profile_width_m": b, "profile_depth_m": h,
            "flange_thickness_m": tf, "strips": strips,
            "expected_area_m2": math.fsum(s["clipped_area_m2"] for s in strips)}


def audit_contact_patches(joints, generated, snapshot, manifest):
    reports = []
    for joint_id, joint in joints.items():
        definition = joint["definition"]
        for index, contact in enumerate(definition["contacts"]):
            checks = []
            report = {"joint_id": str(joint_id), "family": definition["family"], "contact_index": index,
                      "endpoints": contact, "engineering_approval": False, "load_path_verified": False, "checks": checks}
            reports.append(report)
            try:
                endpoints = [contact["from"], contact["to"]]
                triangles = [endpoint_triangles(e, joint_id, snapshot, manifest) for e in endpoints]
                result = independent_triangle_patches(*triangles)
                report["measured_contact_patch"] = result
                record(checks, "positive_area_patches_have_nonoverlapping_interiors", result["patches_nonoverlapping"], overlapping_patch_count=len(result["overlapping_patches"]))
                member_ends = [e for e in endpoints if e["kind"] == "MEMBER"]
                component_ends = [e for e in endpoints if e["kind"] == "COMPONENT"]
                clearance = 0.
                if len(member_ends) == len(component_ends) == 1:
                    member_ref = member_ends[0]["member"]
                    member = generated["members"][member_ref["member_id"]]
                    component = definition["parameters"]["components"][component_ends[0]["key"]]
                    prism = component["prism"]
                    if member["role"] != "COLUMN":
                        pf = frame(generated, prism["frame"]["anchor"])
                        pn = unit(to_world(pf, prism.get("axes_local", [[1, 0, 0], [0, 1, 0], [0, 0, 1]])[2]))
                        mf = frame(generated, {"member": member_ref, "end": "START"})
                        for p in definition["preparations"]:
                            if p["target"]["member"] == member_ref:
                                plane = end_plane(generated, mf, p, p["target"]["end"])
                                if abs(dot(plane["n"], pn)) >= 1.-TOL["axes"]:
                                    clearance = max(clearance, p["clearance_mm"]*.001)
                    if member["role"] == "COLUMN" and definition["family"] in ("KM05", "KM07"):
                        expected = analytical_column_side_area(member_ref, prism, generated, definition)
                        report["independent_column_side_area"] = expected
                        record(checks, "actual_column_side_patch_area_equals_parameter_integral", close(result["area_m2"], expected["expected_area_m2"], TOL["area_absolute_m2"], TOL["relative"]),
                               observed_clipped_triangle_area_m2=result["area_m2"], independently_integrated_parameter_area_m2=expected["expected_area_m2"])
                if clearance > TOL["plane_m"]:
                    record(checks, "requested_clearance_has_zero_coplanar_contact_area", result["area_m2"] <= TOL["area_absolute_m2"],
                           requested_clearance_m=clearance, measured_contact_area_m2=result["area_m2"],
                           scope="Existing cap oracle separately verifies the actual perpendicular gap")
                else:
                    record(checks, "declared_zero_clearance_pair_has_positive_actual_contact_patch", result["area_m2"] > TOL["area_absolute_m2"],
                           measured_contact_area_m2=result["area_m2"])
            except (KeyError, ValueError, TypeError, IndexError, ZeroDivisionError) as exc:
                record(checks, "contact_patch_parse_or_arithmetic", False, error=str(exc))
            report["status"] = "PASS" if all(c["passed"] for c in checks) else "FAIL"
    return reports


def audit(run):
    paths = {name: run/name for name in ("project.native.json", "joint-index.json", "scene-manifest.json")}
    native, joint_index, manifest = (read_json(paths[name]) for name in paths)
    document = native["document"]
    configured = document["structural_configurator"]["current"]
    generated = configured["generated"]
    profiles = {p["id"]: p for p in configured["building"]["profiles"]}
    joints = document["joints"]["state"]["joints"]
    snapshot = joint_index["derived_geometry_snapshot"]
    if not isinstance(snapshot, dict):
        raise ValueError("joint geometry snapshot missing")
    checks, bodies = [], []
    report = {"schema_version": 1, "status": "FAIL", "scope": "Independent numerical triangle/recipe consistency only",
              "engineering_approval": False, "contact_verified": False, "weld_verified": False,
              "load_path_verified": False, "exact_brep_verified": False, "physical_mass_verified": False,
              "gui_verified": False, "source_geometry_algorithm_called": False,
              "expected_mesh_generated": False, "tolerances": TOL,
              "run": str(run.resolve()), "created_utc": datetime.now(timezone.utc).isoformat(),
              "inputs": {name: {"sha256": sha(path), "bytes": path.stat().st_size} for name, path in paths.items()},
              "checks": checks, "bodies": bodies}
    uuid, revision = document["document_uuid"], document["revision"]
    record(checks, "all_document_source_identities_match", all(s["document_uuid"] == uuid and s["document_revision"] == revision for s in (joint_index, snapshot["source"], manifest["source"])), document_uuid=uuid, document_revision=revision)
    record(checks, "native_format_supports_joints", int(native["format_version"]) >= 9)
    record(checks, "native_file_fingerprint_matches_exported_bindings", manifest["document_fingerprint"] == joint_index["document_fingerprint"] == sha(paths["project.native.json"]))
    record(checks, "joint_index_domain_equals_native_authority", joint_index["joint_domain"] == document["joints"])
    record(checks, "scene_observation_equals_native_configurator_authority", manifest["model_observation"]["configured_building"] == configured,
           scope="Includes stable analytical endpoints, member IDs, orientation and profile dimensions")
    record(checks, "authored_and_generated_profiles_equal", {p["id"]: p for p in generated["profiles"]} == profiles)
    stamp = snapshot["source"]
    record(checks, "joint_snapshot_configurator_binding", all(stamp[k] == v for k, v in {
        "building_id": generated["id"], "config_fingerprint": generated["config_fingerprint"],
        "graph_fingerprint": generated["graph_fingerprint"], "input_fingerprint": configured["input_fingerprint"]}.items()))
    preparations = defaultdict(list)
    expected_members, expected_components = set(), {}
    for joint_id, joint in joints.items():
        definition = joint["definition"]
        for member in definition["members"]:
            if member["building_id"] != generated["id"]:
                raise ValueError("joint declared member from another building")
        for p in definition["preparations"]:
            expected_members.add(p["target"]["member"]["member_id"])
            preparations[(p["target"]["member"]["member_id"], p["target"]["end"])].append(p)
        for key, component in definition["parameters"]["components"].items():
            if component["kind"] in ("PLATE", "GUSSET"):
                expected_components[str(joint_id)+"/"+key] = component
    actual_member_ids = [m["member"]["member_id"] for m in snapshot["prepared_members"]]
    record(checks, "all_preparation_target_members_have_one_body", set(actual_member_ids) == expected_members and len(actual_member_ids) == len(set(actual_member_ids)),
           expected=sorted(expected_members), actual=sorted(actual_member_ids))
    record(checks, "all_supported_components_have_one_body", set(snapshot["components"]) == set(expected_components),
           expected=sorted(expected_components), actual=sorted(snapshot["components"]))
    record(checks, "nonempty_joint_geometry", bool(actual_member_ids) and bool(snapshot["components"]))
    for item in snapshot["prepared_members"]:
        try:
            bodies.append(audit_member(item, generated, profiles, preparations, manifest))
        except (KeyError, ValueError, TypeError, IndexError, ZeroDivisionError) as exc:
            bodies.append({"kind": "prepared_member", "id": item.get("member", {}).get("member_id"), "checks": [{"name": "body_parse_or_arithmetic", "passed": False, "error": str(exc)}]})
    for component_id, body in snapshot["components"].items():
        try:
            bodies.append(audit_plate(component_id, body, expected_components[component_id], generated, manifest))
        except (KeyError, ValueError, TypeError, IndexError, ZeroDivisionError) as exc:
            bodies.append({"kind": "component", "id": component_id, "checks": [{"name": "body_parse_or_arithmetic", "passed": False, "error": str(exc)}]})
    contacts = audit_cap_contacts(joints, generated, snapshot)
    report["declared_cap_contacts"] = contacts
    patches = audit_contact_patches(joints, generated, snapshot, manifest)
    report["declared_contact_patches"] = patches
    all_checks = checks + [c for body in bodies for c in body["checks"]] + [c for contact in contacts+patches for c in contact["checks"]]
    failures = [{"body": body["id"], "check": c["name"]} for body in bodies for c in body["checks"] if not c["passed"]]
    failures += [{"body": None, "check": c["name"]} for c in checks if not c["passed"]]
    failures += [{"body": contact.get("member_id"), "joint_id": contact["joint_id"], "check": c["name"]} for contact in contacts+patches for c in contact["checks"] if not c["passed"]]
    report["summary"] = {"checks": len(all_checks), "passed": sum(c["passed"] for c in all_checks), "failed": len(failures),
                         "prepared_member_bodies": len(snapshot["prepared_members"]), "component_bodies": len(snapshot["components"]),
                         "cap_contacts_measured": sum(c.get("cap_contact_checked", False) for c in contacts),
                         "declared_pairs_with_independent_patch_measurement": len(patches),
                         "side_contacts_outside_cap_oracle": sum(c["status"] == "SIDE_CONTACT_NOT_COVERED_BY_CAP_ORACLE" for c in contacts), "failures": failures}
    report["status"] = "PASS" if not failures else "FAIL"
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    if args.output.exists():
        parser.error("--output must be a new path; existing evidence is preserved")
    try:
        result = audit(args.run)
    except (OSError, ValueError, KeyError, TypeError, IndexError, ZeroDivisionError) as exc:
        result = {"schema_version": 1, "status": "FAIL", "run": str(args.run.resolve()),
                  "scope": "Independent numerical audit; input/schema failure", "engineering_approval": False,
                  "error": type(exc).__name__ + ": " + str(exc)}
    with args.output.open("x", encoding="utf-8") as stream:
        json.dump(result, stream, indent=2, allow_nan=False)
        stream.write("\n")
    print(json.dumps({"status": result["status"], "report": str(args.output.resolve()), "summary": result.get("summary"), "error": result.get("error")}, allow_nan=False))
    return 0 if result["status"] == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main())
