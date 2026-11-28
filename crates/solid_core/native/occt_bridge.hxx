#pragma once

#include <cstdint>
#include <memory>

#include <TopoDS_Shape.hxx>
#include <rust/cxx.h>

namespace solid_core::native {

struct Point3;
struct NativeObservation;
struct NativeMesh;

// Own a BRep handle. The Rust side only receives an opaque unique_ptr.
class Shape final {
public:
  explicit Shape(TopoDS_Shape value);
  const TopoDS_Shape& value() const noexcept;

private:
  TopoDS_Shape value_;
};

std::unique_ptr<Shape> make_box(Point3 origin, Point3 size);
std::unique_ptr<Shape> make_sphere(Point3 center, double radius);
std::unique_ptr<Shape> make_cylinder(Point3 base, Point3 axis, double radius,
                                     double height);
std::unique_ptr<Shape> make_extrusion(rust::Slice<const Point3> points,
                                      rust::Slice<const std::uint32_t> ring_ends,
                                      Point3 direction);
std::unique_ptr<Shape> difference(const Shape& base, const Shape& tool);
NativeObservation observe(const Shape& shape);
// Internal diagnostic only; not a persistent/public solid representation.
rust::String brep_content_witness(const Shape& shape);
NativeMesh tessellate(const Shape& shape, double linear_deflection,
                      double angular_deflection, std::uint32_t max_triangles);
rust::String kernel_version();
rust::String kernel_header_version();
bool has_runtime_version();

} // namespace solid_core::native
