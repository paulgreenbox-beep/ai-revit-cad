#include "solid_core/src/occt.rs.h"

#include <BRepAlgoAPI_Cut.hxx>
#include <BRepBndLib.hxx>
#include <BRep_Builder.hxx>
#include <BRepBuilderAPI_Copy.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepBuilderAPI_MakePolygon.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepGProp.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepPrimAPI_MakeBox.hxx>
#include <BRepPrimAPI_MakeCylinder.hxx>
#include <BRepPrimAPI_MakePrism.hxx>
#include <BRepPrimAPI_MakeSphere.hxx>
#include <BRep_Tool.hxx>
#include <BRepTools.hxx>
#include <Bnd_Box.hxx>
#include <GProp_GProps.hxx>
#include <Poly_Triangle.hxx>
#include <Poly_Triangulation.hxx>
#include <Standard_Failure.hxx>
#include <Standard_Version.hxx>
#if __has_include(<Standard_VersionInfo.hxx>)
#include <Standard_VersionInfo.hxx>
#define SOLID_CORE_HAS_RUNTIME_VERSION 1
#else
#define SOLID_CORE_HAS_RUNTIME_VERSION 0
#endif
#include <TopAbs_Orientation.hxx>
#include <TopAbs_ShapeEnum.hxx>
#include <TopExp_Explorer.hxx>
#include <TopLoc_Location.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Face.hxx>
#include <TopoDS_Compound.hxx>
#include <TopoDS_Iterator.hxx>
#include <TopoDS_Wire.hxx>
#include <TopTools_ListOfShape.hxx>
#include <gp_Ax2.hxx>
#include <gp_Dir.hxx>
#include <gp_Pnt.hxx>
#include <gp_Trsf.hxx>
#include <gp_Vec.hxx>

#include <cmath>
#include <cstddef>
#include <cstdint>
#include <initializer_list>
#include <limits>
#include <memory>
#include <locale>
#include <sstream>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

#if OCC_VERSION_MAJOR < 7 || (OCC_VERSION_MAJOR == 7 && OCC_VERSION_MINOR < 8)
#error "solid_core requires OCCT 7.8 or newer"
#endif

namespace solid_core::native {
namespace {

std::string bounded_text(const char* source) {
  if (source == nullptr) {
    return "unknown native error";
  }
  std::size_t length = 0;
  while (length < 200 && source[length] != '\0') {
    ++length;
  }
  return std::string(source, length);
}

template <class Work>
auto guarded(const char* operation, Work&& work) -> decltype(work()) {
  try {
    return work();
  } catch (const Standard_Failure& error) {
    throw std::runtime_error(std::string(operation) + ": " +
                             bounded_text(error.GetMessageString()));
  } catch (const std::exception& error) {
    throw std::runtime_error(std::string(operation) + ": " +
                             bounded_text(error.what()));
  } catch (...) {
    throw std::runtime_error(std::string(operation) +
                             ": unknown native exception");
  }
}

bool finite(Point3 p) {
  return std::isfinite(p.x) && std::isfinite(p.y) && std::isfinite(p.z);
}

gp_Pnt to_point(Point3 p) { return gp_Pnt(p.x, p.y, p.z); }
gp_Vec to_vector(Point3 p) { return gp_Vec(p.x, p.y, p.z); }
Point3 from_point(const gp_Pnt& p) { return Point3{p.X(), p.Y(), p.Z()}; }

void require_finite(Point3 p) {
  if (!finite(p)) {
    throw std::runtime_error("nonfinite point or vector");
  }
}

void require_positive(double value) {
  if (!std::isfinite(value) || value <= 0.0) {
    throw std::runtime_error("dimension must be finite and positive");
  }
}

std::uint32_t count_solids(const TopoDS_Shape& value) {
  if (value.IsNull()) {
    return 0;
  }
  std::uint64_t count = 0;
  for (TopExp_Explorer explorer(value, TopAbs_SOLID); explorer.More();
       explorer.Next()) {
    ++count;
    if (count > std::numeric_limits<std::uint32_t>::max()) {
      throw std::runtime_error("solid count exceeds u32");
    }
  }
  return static_cast<std::uint32_t>(count);
}

TopoDS_Shape empty_compound() {
  TopoDS_Compound compound;
  BRep_Builder builder;
  builder.MakeCompound(compound);
  return compound;
}

bool is_empty_topology(const TopoDS_Shape& value) {
  if (value.IsNull()) {
    return true;
  }
  if (value.ShapeType() != TopAbs_COMPOUND) {
    return false;
  }
  TopoDS_Iterator children(value);
  return !children.More();
}

std::unique_ptr<Shape> checked_shape(TopoDS_Shape value, bool allow_empty) {
  if (value.IsNull()) {
    if (!allow_empty) {
      throw std::runtime_error("OCCT returned a null shape");
    }
    value = empty_compound();
  }
  const bool empty = is_empty_topology(value);
  if (empty && !allow_empty) {
    throw std::runtime_error("OCCT result contains no solid");
  }
  if (!empty && count_solids(value) == 0) {
    throw std::runtime_error("zero-solid OCCT result has nonempty topology");
  }
  BRepCheck_Analyzer checker(value);
  if (!checker.IsValid()) {
    throw std::runtime_error("OCCT BRepCheck rejected result");
  }
  return std::make_unique<Shape>(std::move(value));
}

TopoDS_Wire make_ring(rust::Slice<const Point3> points, std::size_t begin,
                     std::size_t end) {
  if (end < begin || end - begin < 3) {
    throw std::runtime_error("profile ring has fewer than three vertices");
  }
  BRepBuilderAPI_MakePolygon polygon;
  for (std::size_t i = begin; i < end; ++i) {
    require_finite(points[i]);
    polygon.Add(to_point(points[i]));
  }
  polygon.Close();
  if (!polygon.IsDone()) {
    throw std::runtime_error("OCCT could not close profile ring");
  }
  return polygon.Wire();
}

void require_valid_tessellation(double linear, double angular,
                                std::uint32_t max_triangles) {
  if (!std::isfinite(linear) || !std::isfinite(angular) || linear <= 0.0 ||
      angular <= 0.0 || angular > 3.14159265358979323846) {
    throw std::runtime_error("invalid tessellation deflection");
  }
  if (max_triangles == 0 || max_triangles > 1000000) {
    throw std::runtime_error("triangle limit outside 1..1000000");
  }
}

} // namespace

Shape::Shape(TopoDS_Shape value) : value_(std::move(value)) {}

const TopoDS_Shape& Shape::value() const noexcept { return value_; }

std::unique_ptr<Shape> make_box(Point3 origin, Point3 size) {
  return guarded("box", [&]() {
    require_finite(origin);
    require_finite(size);
    require_positive(size.x);
    require_positive(size.y);
    require_positive(size.z);
    BRepPrimAPI_MakeBox maker(to_point(origin), size.x, size.y, size.z);
    maker.Build();
    if (!maker.IsDone()) {
      throw std::runtime_error("BRepPrimAPI_MakeBox did not complete");
    }
    return checked_shape(maker.Shape(), false);
  });
}

std::unique_ptr<Shape> make_sphere(Point3 center, double radius) {
  return guarded("sphere", [&]() {
    require_finite(center);
    require_positive(radius);
    BRepPrimAPI_MakeSphere maker(to_point(center), radius);
    maker.Build();
    if (!maker.IsDone()) {
      throw std::runtime_error("BRepPrimAPI_MakeSphere did not complete");
    }
    return checked_shape(maker.Shape(), false);
  });
}

std::unique_ptr<Shape> make_cylinder(Point3 base, Point3 axis, double radius,
                                     double height) {
  return guarded("cylinder", [&]() {
    require_finite(base);
    require_finite(axis);
    require_positive(radius);
    require_positive(height);
    if (to_vector(axis).Magnitude() <= 1.0e-12) {
      throw std::runtime_error("cylinder axis is zero");
    }
    const gp_Ax2 placement(to_point(base),
                           gp_Dir(axis.x, axis.y, axis.z));
    BRepPrimAPI_MakeCylinder maker(placement, radius, height);
    maker.Build();
    if (!maker.IsDone()) {
      throw std::runtime_error("BRepPrimAPI_MakeCylinder did not complete");
    }
    return checked_shape(maker.Shape(), false);
  });
}

std::unique_ptr<Shape> make_extrusion(
    rust::Slice<const Point3> points,
    rust::Slice<const std::uint32_t> ring_ends, Point3 direction) {
  return guarded("extrusion", [&]() {
    require_finite(direction);
    if (to_vector(direction).Magnitude() <= 1.0e-12) {
      throw std::runtime_error("extrusion direction is zero");
    }
    if (points.size() == 0 || ring_ends.size() == 0) {
      throw std::runtime_error("empty extrusion profile");
    }
    std::vector<TopoDS_Wire> rings;
    rings.reserve(ring_ends.size());
    std::size_t begin = 0;
    for (std::uint32_t endpoint : ring_ends) {
      const std::size_t end = endpoint;
      if (end <= begin || end > points.size()) {
        throw std::runtime_error("invalid profile ring endpoint");
      }
      rings.push_back(make_ring(points, begin, end));
      begin = end;
    }
    if (begin != points.size()) {
      throw std::runtime_error("unassigned profile vertices");
    }
    BRepBuilderAPI_MakeFace face(rings.front(), true);
    if (!face.IsDone()) {
      throw std::runtime_error("outer profile is not a planar face");
    }
    for (std::size_t i = 1; i < rings.size(); ++i) {
      face.Add(rings[i]);
    }
    face.Build();
    if (!face.IsDone()) {
      throw std::runtime_error("profile holes did not form a face");
    }
    BRepCheck_Analyzer face_checker(face.Face());
    if (!face_checker.IsValid()) {
      throw std::runtime_error("OCCT BRepCheck rejected profile face");
    }
    BRepPrimAPI_MakePrism prism(face.Face(), to_vector(direction), false, true);
    prism.Build();
    if (!prism.IsDone()) {
      throw std::runtime_error("BRepPrimAPI_MakePrism did not complete");
    }
    return checked_shape(prism.Shape(), false);
  });
}

std::unique_ptr<Shape> difference(const Shape& base, const Shape& tool) {
  return guarded("difference", [&]() {
    if (is_empty_topology(base.value())) {
      return checked_shape(empty_compound(), true);
    }
    if (is_empty_topology(tool.value())) {
      BRepBuilderAPI_Copy copier(base.value(), true, false);
      copier.Build();
      if (!copier.IsDone()) {
        throw std::runtime_error("could not copy base BRep");
      }
      return checked_shape(copier.Shape(), false);
    }
    TopTools_ListOfShape arguments;
    TopTools_ListOfShape tools;
    arguments.Append(base.value());
    tools.Append(tool.value());
    BRepAlgoAPI_Cut cut;
    cut.SetArguments(arguments);
    cut.SetTools(tools);
    cut.SetRunParallel(false);
    cut.SetNonDestructive(true);
    cut.Build();
    if (!cut.IsDone() || cut.HasErrors()) {
      throw std::runtime_error("BRepAlgoAPI_Cut failed");
    }
    return checked_shape(cut.Shape(), true);
  });
}

NativeObservation observe(const Shape& shape) {
  return guarded("observe", [&]() {
    NativeObservation result{};
    result.min = Point3{0.0, 0.0, 0.0};
    result.max = Point3{0.0, 0.0, 0.0};
    const TopoDS_Shape& value = shape.value();
    result.solid_count = count_solids(value);
    result.empty = is_empty_topology(value);
    if (!result.empty && result.solid_count == 0) {
      throw std::runtime_error("zero-solid BRep has nonempty topology");
    }
    if (value.IsNull()) {
      result.valid = result.empty;
      return result;
    }
    BRepCheck_Analyzer checker(value);
    result.valid = checker.IsValid();
    if (!result.valid || result.empty) {
      return result;
    }

    GProp_GProps volume_properties;
    BRepGProp::VolumeProperties(value, volume_properties, true, false, false);
    result.volume_m3 = volume_properties.Mass();
    GProp_GProps area_properties;
    BRepGProp::SurfaceProperties(value, area_properties, false, false);
    result.surface_area_m2 = area_properties.Mass();
    if (!std::isfinite(result.volume_m3) || result.volume_m3 < 0.0 ||
        !std::isfinite(result.surface_area_m2) ||
        result.surface_area_m2 < 0.0) {
      throw std::runtime_error("invalid analytical BRep measurements");
    }

    Bnd_Box bounds;
    BRepBndLib::AddOptimal(value, bounds, false, false);
    if (bounds.IsVoid()) {
      throw std::runtime_error("nonempty solid has void bounding box");
    }
    double xmin, ymin, zmin, xmax, ymax, zmax;
    bounds.Get(xmin, ymin, zmin, xmax, ymax, zmax);
    result.min = Point3{xmin, ymin, zmin};
    result.max = Point3{xmax, ymax, zmax};
    if (!finite(result.min) || !finite(result.max) || xmin >= xmax ||
        ymin >= ymax || zmin >= zmax ||
        !std::isfinite(xmax - xmin) || !std::isfinite(ymax - ymin) ||
        !std::isfinite(zmax - zmin) || result.volume_m3 <= 0.0 ||
        result.surface_area_m2 <= 0.0) {
      throw std::runtime_error("invalid analytical BRep bounds");
    }
    return result;
  });
}

rust::String brep_content_witness(const Shape& shape) {
  return guarded("BRep content witness", [&]() {
    std::ostringstream stream;
    stream.imbue(std::locale::classic());
    // Geometry/topology, tolerances and flags, without display triangulations.
    BRepTools::Write(shape.value(), stream, false, false,
                     TopTools_FormatVersion_CURRENT);
    if (!stream) {
      throw std::runtime_error("could not serialize diagnostic BRep");
    }
    const std::string contents = stream.str();
    if (contents.empty() || contents.size() > 1048576) {
      throw std::runtime_error("diagnostic BRep exceeds bounded witness size");
    }
    return rust::String(contents);
  });
}

NativeMesh tessellate(const Shape& shape, double linear_deflection,
                      double angular_deflection,
                      std::uint32_t max_triangles) {
  return guarded("tessellate", [&]() {
    require_valid_tessellation(linear_deflection, angular_deflection,
                               max_triangles);
    NativeMesh result{};
    if (is_empty_topology(shape.value())) {
      return result;
    }
    if (count_solids(shape.value()) == 0) {
      throw std::runtime_error("cannot tessellate zero-solid nonempty BRep");
    }
    BRepCheck_Analyzer checker(shape.value());
    if (!checker.IsValid()) {
      throw std::runtime_error("cannot tessellate invalid BRep");
    }

    // OCCT attaches triangulations to faces. Mesh a deep copy so the
    // authoritative shape and its analytical queries remain untouched.
    BRepBuilderAPI_Copy copier(shape.value(), true, false);
    copier.Build();
    if (!copier.IsDone()) {
      throw std::runtime_error("could not copy BRep for tessellation");
    }
    TopoDS_Shape mesh_shape = copier.Shape();
    BRepMesh_IncrementalMesh mesher(mesh_shape, linear_deflection, false,
                                    angular_deflection, false);
    if (!mesher.IsDone()) {
      throw std::runtime_error("BRepMesh_IncrementalMesh failed");
    }

    std::size_t triangle_count = 0;
    for (TopExp_Explorer explorer(mesh_shape, TopAbs_FACE); explorer.More();
         explorer.Next()) {
      const TopoDS_Face face = TopoDS::Face(explorer.Current());
      if (face.Orientation() != TopAbs_FORWARD &&
          face.Orientation() != TopAbs_REVERSED) {
        throw std::runtime_error("unsupported face orientation in mesh");
      }
      TopLoc_Location location;
      const Handle(Poly_Triangulation) triangulation =
          BRep_Tool::Triangulation(face, location);
      if (triangulation.IsNull()) {
        throw std::runtime_error("face has no triangulation");
      }
      const gp_Trsf& transform = location.Transformation();
      for (Standard_Integer i = 1; i <= triangulation->NbTriangles(); ++i) {
        if (triangle_count >= max_triangles) {
          throw std::runtime_error("tessellation exceeds triangle limit");
        }
        Standard_Integer a, b, c;
        triangulation->Triangle(i).Get(a, b, c);
        if (a < 1 || b < 1 || c < 1 ||
            a > triangulation->NbNodes() ||
            b > triangulation->NbNodes() ||
            c > triangulation->NbNodes() || a == b || b == c || a == c) {
          throw std::runtime_error("invalid OCCT mesh triangle");
        }
        if (face.Orientation() == TopAbs_REVERSED) {
          std::swap(b, c);
        }
        const std::uint32_t start =
            static_cast<std::uint32_t>(result.vertices.size());
        for (Standard_Integer node : {a, b, c}) {
          const gp_Pnt vertex = triangulation->Node(node).Transformed(transform);
          const Point3 point = from_point(vertex);
          if (!finite(point)) {
            throw std::runtime_error("nonfinite OCCT mesh vertex");
          }
          result.vertices.push_back(point);
        }
        result.indices.push_back(start);
        result.indices.push_back(start + 1);
        result.indices.push_back(start + 2);
        ++triangle_count;
      }
    }
    if (triangle_count == 0) {
      throw std::runtime_error("nonempty BRep produced no triangles");
    }
    return result;
  });
}

rust::String kernel_version() {
#if SOLID_CORE_HAS_RUNTIME_VERSION
  return rust::String(OCCT_Version_String_Complete());
#else
  return rust::String(OCC_VERSION_COMPLETE);
#endif
}

rust::String kernel_header_version() { return rust::String(OCC_VERSION_COMPLETE); }
bool has_runtime_version() { return SOLID_CORE_HAS_RUNTIME_VERSION != 0; }

} // namespace solid_core::native
