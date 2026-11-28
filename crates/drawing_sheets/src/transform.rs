//! Metre model coordinates to bottom-left millimetre paper space.
//! Screen DPI and viewport dimensions never alter the declared physical scale.
use crate::{PaperRect, SheetViewport, SheetsError, SheetsResult, MAX_MODEL_COORDINATE_M, MAX_PAPER_DIMENSION_MM, MAX_SCALE_DENOMINATOR};
use drafting_core::Point2;

const MAX_TRANSFORMED_ABS_MM: f64 = 1.0e12;

fn invalid(path:&str,message:&str)->SheetsError{SheetsError::InvalidInput{path:path.into(),message:message.into()}}
fn finite_point(point:Point2,path:&str,limit:f64)->SheetsResult<()> {
    if !point.is_finite() || point.x.abs()>limit || point.y.abs()>limit {
        return Err(invalid(path,"point is not finite or exceeds the coordinate budget"));
    }
    Ok(())
}
fn validate_rect_with_slack(rect:PaperRect,slack_mm:f64)->SheetsResult<()> {
    if [rect.x_mm,rect.y_mm,rect.width_mm,rect.height_mm].iter().any(|v|!v.is_finite())
        || rect.width_mm<=0.0 || rect.height_mm<=0.0
        || rect.width_mm>MAX_PAPER_DIMENSION_MM+slack_mm || rect.height_mm>MAX_PAPER_DIMENSION_MM+slack_mm
        || rect.x_mm.abs()>MAX_PAPER_DIMENSION_MM+slack_mm || rect.y_mm.abs()>MAX_PAPER_DIMENSION_MM+slack_mm
    {return Err(invalid("paper_rect","invalid finite bounded paper rectangle"));}
    Ok(())
}
fn validate_rect(rect:PaperRect)->SheetsResult<()>{validate_rect_with_slack(rect,0.0)}
fn validate_transform(viewport:&SheetViewport)->SheetsResult<()> {
    validate_rect(viewport.rect_mm)?;
    finite_point(viewport.model_center_m,"viewport.model_center_m",MAX_MODEL_COORDINATE_M)?;
    if !viewport.scale_denominator.is_finite() || !(1.0e-6..=MAX_SCALE_DENOMINATOR).contains(&viewport.scale_denominator)
        || !viewport.rotation_rad.is_finite() || viewport.rotation_rad.abs()>std::f64::consts::TAU {
        return Err(invalid("viewport.transform","scale or rotation exceeds the finite transform budget"));
    }
    Ok(())
}

/// Declared 1:N scale: one metre prints as 1000/N millimetres.
pub fn model_to_paper(viewport:&SheetViewport,point_m:Point2)->SheetsResult<Point2> {
    validate_transform(viewport)?;
    finite_point(point_m,"model_point",MAX_MODEL_COORDINATE_M)?;
    let dx=point_m.x-viewport.model_center_m.x;
    let dy=point_m.y-viewport.model_center_m.y;
    let (sin,cos)=viewport.rotation_rad.sin_cos();
    let factor=1000.0/viewport.scale_denominator;
    let center=viewport.rect_mm.center();
    let paper=Point2::new(
        (cos.mul_add(dx,-sin*dy)).mul_add(factor,center.x),
        (sin.mul_add(dx,cos*dy)).mul_add(factor,center.y),
    );
    finite_point(paper,"paper_point",MAX_TRANSFORMED_ABS_MM)?;
    Ok(paper)
}

pub fn paper_to_model(viewport:&SheetViewport,point_mm:Point2)->SheetsResult<Point2> {
    validate_transform(viewport)?;
    finite_point(point_mm,"paper_point",MAX_TRANSFORMED_ABS_MM)?;
    let center=viewport.rect_mm.center();
    let dx=point_mm.x-center.x;
    let dy=point_mm.y-center.y;
    let factor=viewport.scale_denominator/1000.0;
    let (sin,cos)=viewport.rotation_rad.sin_cos();
    let model=Point2::new(
        (cos.mul_add(dx,sin*dy)).mul_add(factor,viewport.model_center_m.x),
        ((-sin).mul_add(dx,cos*dy)).mul_add(factor,viewport.model_center_m.y),
    );
    finite_point(model,"model_point",MAX_MODEL_COORDINATE_M)?;
    Ok(model)
}

/// Liang-Barsky clipping in paper millimetres. The PDF also applies the same
/// rectangle as a hard vector clipping path for stroke and curve coverage.
pub fn clip_line_to_rect(rect:PaperRect,start_mm:Point2,end_mm:Point2)->SheetsResult<Option<[Point2;2]>> {
    // Compilation may expand a viewport by half its bounded physical stroke
    // width before clipping centerlines. The original rect remains the PDF
    // hard clip; persisted viewport transforms retain the strict paper bound.
    validate_rect_with_slack(rect,20.0)?;
    finite_point(start_mm,"line.start_mm",MAX_TRANSFORMED_ABS_MM)?;
    finite_point(end_mm,"line.end_mm",MAX_TRANSFORMED_ABS_MM)?;
    let dx=end_mm.x-start_mm.x;
    let dy=end_mm.y-start_mm.y;
    let right=rect.x_mm+rect.width_mm;
    let top=rect.y_mm+rect.height_mm;
    let mut enter=0.0_f64;
    let mut leave=1.0_f64;
    for (p,q) in [(-dx,start_mm.x-rect.x_mm),(dx,right-start_mm.x),(-dy,start_mm.y-rect.y_mm),(dy,top-start_mm.y)] {
        if p==0.0 {if q<0.0{return Ok(None);}continue;}
        let t=q/p;
        if p<0.0 {enter=enter.max(t);}else{leave=leave.min(t);}
        if enter>leave{return Ok(None);}
    }
    let make_point=|t:f64| Point2::new(dx.mul_add(t,start_mm.x).clamp(rect.x_mm,right),dy.mul_add(t,start_mm.y).clamp(rect.y_mm,top));
    let start=make_point(enter);
    let end=make_point(leave);
    finite_point(start,"clipped.start_mm",MAX_TRANSFORMED_ABS_MM)?;
    finite_point(end,"clipped.end_mm",MAX_TRANSFORMED_ABS_MM)?;
    Ok(Some([start,end]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PrintStyle,SavedViewId,SheetViewportId};
    fn viewport(scale:f64)->SheetViewport{SheetViewport{id:SheetViewportId::new(1),name:"Plan".into(),caption:"Plan".into(),saved_view_id:SavedViewId::new(2),rect_mm:PaperRect{x_mm:20.0,y_mm:30.0,width_mm:200.0,height_mm:100.0},model_center_m:Point2::new(0.0,0.0),scale_denominator:scale,rotation_rad:0.0,hidden_layer_ids:vec![],scale_locked:false,print_style:PrintStyle::default()}}
    fn near(a:f64,b:f64){assert!((a-b).abs()<1.0e-9,"{a} != analytical {b}");}
    #[test]
    fn five_metre_line_prints_at_independent_declared_scales(){
        for (n,expected_mm) in [(50.0,100.0),(100.0,50.0)] {
            let view=viewport(n);
            let a=model_to_paper(&view,Point2::new(0.0,0.0)).unwrap();
            let b=model_to_paper(&view,Point2::new(5.0,0.0)).unwrap();
            near(b.x-a.x,expected_mm);near(b.y-a.y,0.0);
        }
    }
    #[test]
    fn rotation_inverse_and_resizing_preserve_physical_scale(){
        let mut view=viewport(50.0);view.rotation_rad=std::f64::consts::FRAC_PI_2;
        let point=model_to_paper(&view,Point2::new(5.0,0.0)).unwrap();
        near(point.x,120.0);near(point.y,180.0);
        let inverse=paper_to_model(&view,point).unwrap();near(inverse.x,5.0);near(inverse.y,0.0);
        view.rect_mm.width_mm=300.0;
        let a=model_to_paper(&view,Point2::new(0.0,0.0)).unwrap();let b=model_to_paper(&view,Point2::new(5.0,0.0)).unwrap();
        near(a.distance(b),100.0);near(view.scale_denominator,50.0);
    }
    #[test]
    fn clipping_matches_rectangle_intersections_and_keeps_tangency(){
        let rect=PaperRect{x_mm:10.0,y_mm:20.0,width_mm:100.0,height_mm:50.0};
        let [a,b]=clip_line_to_rect(rect,Point2::new(-50.0,45.0),Point2::new(150.0,45.0)).unwrap().unwrap();
        near(a.x,10.0);near(a.y,45.0);near(b.x,110.0);near(b.y,45.0);
        assert!(clip_line_to_rect(rect,Point2::new(-5.0,0.0),Point2::new(5.0,10.0)).unwrap().is_none());
        let [a,b]=clip_line_to_rect(rect,Point2::new(-10.0,20.0),Point2::new(150.0,20.0)).unwrap().unwrap();
        near(a.x,10.0);near(b.x,110.0);near(a.y,20.0);near(b.y,20.0);
    }
    #[test]
    fn model_rebasing_precedes_scaling_and_invalid_numbers_are_refused(){
        let mut view=viewport(100.0);view.model_center_m=Point2::new(1.0e9,-1.0e9);
        let a=model_to_paper(&view,view.model_center_m).unwrap();
        let b=model_to_paper(&view,Point2::new(1.0e9+5.0,-1.0e9)).unwrap();near(b.x-a.x,50.0);
        view.scale_denominator=0.0;assert!(model_to_paper(&view,Point2::new(0.0,0.0)).is_err());
        assert!(clip_line_to_rect(PaperRect{x_mm:0.0,y_mm:0.0,width_mm:10.0,height_mm:10.0},Point2::new(f64::NAN,0.0),Point2::new(0.0,0.0)).is_err());
    }
    #[test]
    fn maximum_page_accepts_derived_stroke_padding_without_expanding_viewport_domain(){
        let padded=PaperRect{x_mm:-5.0,y_mm:-5.0,width_mm:5010.0,height_mm:5010.0};
        let [a,b]=clip_line_to_rect(padded,Point2::new(-10.0,100.0),Point2::new(5010.0,100.0)).unwrap().unwrap();
        near(a.x,-5.0);near(b.x,5005.0);near(a.y,100.0);near(b.y,100.0);
        let mut invalid_view=viewport(50.0);invalid_view.rect_mm.width_mm=5010.0;
        assert!(model_to_paper(&invalid_view,Point2::new(0.0,0.0)).is_err());
    }
}
