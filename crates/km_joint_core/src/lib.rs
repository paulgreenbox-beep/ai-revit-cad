//! Source-bound, restricted physical joint geometry. No engineering acceptance is implied.
use serde::{Deserialize, Serialize, Deserializer};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use structural_configurator::{BuildingConfig, GeneratedBuilding, SemanticId, Provenance};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag="code", rename_all="SCREAMING_SNAKE_CASE", deny_unknown_fields)]
pub enum JointError {
    Invalid { message:String }, MissingReference { entity:String, id:String },
    PhysicalProfileMissing { member_id:String }, PreparationConflict { member_id:String, end:MemberEnd },
    JointGeometryNotSupported { operation:String }, GeometryInvalid { message:String },
}
impl std::fmt::Display for JointError { fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result { write!(f,"{self:?}") } }
impl std::error::Error for JointError {}
fn invalid(s:impl Into<String>)->JointError { JointError::Invalid{message:s.into()} }
fn geom(s:impl Into<String>)->JointError { JointError::GeometryInvalid{message:s.into()} }
fn unsupported(s:impl Into<String>)->JointError { JointError::JointGeometryNotSupported{operation:s.into()} }
fn valid_key(s:&str)->bool { !s.is_empty() && s.len()<=96 && s.bytes().all(|b|b.is_ascii_alphanumeric() || b"_-".contains(&b)) }

#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord,Hash)]
pub struct JointId(u64);
impl JointId { pub fn new(v:u64)->Result<Self,JointError>{if v==0 {Err(invalid("zero joint id"))}else{Ok(Self(v))}} pub fn as_u64(self)->u64 { self.0 } pub fn get(self)->u64 {self.0} }
impl std::fmt::Display for JointId {fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{write!(f,"{}",self.0)}}
impl Serialize for JointId {fn serialize<S:serde::Serializer>(&self,s:S)->Result<S::Ok,S::Error>{s.serialize_str(&self.0.to_string())}}
impl<'de> Deserialize<'de> for JointId {fn deserialize<D:Deserializer<'de>>(d:D)->Result<Self,D::Error>{ let s=String::deserialize(d)?; let n=s.parse::<u64>().map_err(serde::de::Error::custom)?; if n==0||n.to_string()!=s{return Err(serde::de::Error::custom("noncanonical joint id"))} Ok(Self(n)) }}
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord,Hash,Serialize)]
#[serde(transparent)] pub struct ComponentKey(String);
impl ComponentKey {pub fn new(s:impl Into<String>)->Result<Self,JointError>{let s=s.into();if !valid_key(&s){return Err(invalid("invalid component key"))}Ok(Self(s))} pub fn as_str(&self)->&str{&self.0}}
impl<'de> Deserialize<'de> for ComponentKey {fn deserialize<D:Deserializer<'de>>(d:D)->Result<Self,D::Error>{Self::new(String::deserialize(d)?).map_err(serde::de::Error::custom)}}
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord,Hash)] pub struct JointComponentId {joint_id:JointId,key:ComponentKey}
impl JointComponentId {pub fn new(joint_id:JointId,key:ComponentKey)->Self{Self{joint_id,key}} pub fn joint_id(&self)->JointId{self.joint_id} pub fn key(&self)->&ComponentKey{&self.key}}
impl Serialize for JointComponentId {fn serialize<S:serde::Serializer>(&self,s:S)->Result<S::Ok,S::Error>{s.serialize_str(&format!("{}/{}",self.joint_id,self.key.0))}}
impl<'de> Deserialize<'de> for JointComponentId {fn deserialize<D:Deserializer<'de>>(d:D)->Result<Self,D::Error>{let s=String::deserialize(d)?;let (a,b)=s.split_once('/').ok_or_else(||serde::de::Error::custom("invalid component id"))?; let n=a.parse::<u64>().map_err(serde::de::Error::custom)?; if n==0||n.to_string()!=a{return Err(serde::de::Error::custom("noncanonical component id"))} Ok(Self::new(JointId(n),ComponentKey::new(b).map_err(serde::de::Error::custom)?))}}
fn unique_map<'de,D,K,V>(d:D)->Result<BTreeMap<K,V>,D::Error> where D:Deserializer<'de>,K:Deserialize<'de>+Ord,V:Deserialize<'de>{struct Visitor<K,V>(std::marker::PhantomData<(K,V)>);impl<'de,K:Deserialize<'de>+Ord,V:Deserialize<'de>> serde::de::Visitor<'de> for Visitor<K,V>{type Value=BTreeMap<K,V>;fn expecting(&self,f:&mut std::fmt::Formatter)->std::fmt::Result{f.write_str("map with unique keys")}fn visit_map<A:serde::de::MapAccess<'de>>(self,mut a:A)->Result<Self::Value,A::Error>{let mut m=BTreeMap::new();while let Some((k,v))=a.next_entry()?{if m.insert(k,v).is_some(){return Err(serde::de::Error::custom("duplicate map key"))}}Ok(m)}}d.deserialize_map(Visitor(std::marker::PhantomData))}
fn unique_set<'de,D,T>(d:D)->Result<BTreeSet<T>,D::Error> where D:Deserializer<'de>,T:Deserialize<'de>+Ord {struct Visitor<T>(std::marker::PhantomData<T>);impl<'de,T:Deserialize<'de>+Ord> serde::de::Visitor<'de> for Visitor<T>{type Value=BTreeSet<T>;fn expecting(&self,f:&mut std::fmt::Formatter)->std::fmt::Result{f.write_str("sequence with unique values")}fn visit_seq<A:serde::de::SeqAccess<'de>>(self,mut a:A)->Result<Self::Value,A::Error>{let mut s=BTreeSet::new();while let Some(v)=a.next_element()?{if !s.insert(v){return Err(serde::de::Error::custom("duplicate set item"))}}Ok(s)}}d.deserialize_seq(Visitor(std::marker::PhantomData))}
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct ConnectedMemberRef {pub building_id:SemanticId,pub member_id:SemanticId}
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
#[serde(rename_all="SCREAMING_SNAKE_CASE")] pub enum MemberEnd {Start,End}
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct MemberEndRef {pub member:ConnectedMemberRef,pub end:MemberEnd}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct JointEditSource {pub operation_id:u64,pub document_uuid:String,pub revision:u64}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="SCREAMING_SNAKE_CASE")] pub enum JointFamily {Km01,Km02,Km03,Km04,Km05,Km06,Km07,Km08,Km09,Km10,Km11,Km12}
/// Frame axes are current anchor member u,v,e; origin is its chosen current node.
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct JointFrameBinding {pub anchor:MemberEndRef}
/// Plane follows a current anchor: point offsets are mm in u,v,e; normal is in that frame.
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct PlaneRecipe {pub frame:JointFrameBinding,pub point_mm:[f64;3],pub normal:[f64;3]}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct MemberPreparation {pub target:MemberEndRef,pub plane:PlaneRecipe,pub clearance_mm:f64,pub overrun_mm:f64,pub provenance:Provenance}
/// Origin is in the current anchor frame; axes_local rows U,V,N are expressed in its u,v,e. Polygon is in U,V and extrusion follows N; lengths are mm.
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct PlatePrism {pub frame:JointFrameBinding,#[serde(default="identity_axes")] pub axes_local:[[f64;3];3],pub origin_mm:[f64;3],pub polygon_mm:Vec<[f64;2]>,pub thickness_mm:f64,pub material_id:SemanticId,pub provenance:Provenance}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="SCREAMING_SNAKE_CASE",deny_unknown_fields)] pub enum JointComponentDefinition {Plate { prism:PlatePrism }, Gusset { prism:PlatePrism }, Unsupported { operation:String }}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct JointParameters {#[serde(deserialize_with="unique_map")] pub components:BTreeMap<ComponentKey,JointComponentDefinition>}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="SCREAMING_SNAKE_CASE")] pub enum JointGeometryScope {Km01PlateContactPartial,Km05GussetPlanar,Km07EavePlanar,Km08RidgePlanar}
fn identity_axes()->[[f64;3];3]{[[1.,0.,0.],[0.,1.,0.],[0.,0.,1.]]}
fn valid_plate_axes(a:[[f64;3];3])->bool {a.iter().flatten().all(|x|x.is_finite()) && a.iter().all(|v|(dot(*v,*v)-1.).abs()<=1e-9) && dot(a[0],a[1]).abs()<=1e-9 && dot(a[0],a[2]).abs()<=1e-9 && dot(a[1],a[2]).abs()<=1e-9 && dot(cross(a[0],a[1]),a[2])>=1.-1e-9}
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="SCREAMING_SNAKE_CASE",deny_unknown_fields)] pub enum ContactEndpoint {Member{member:ConnectedMemberRef},Component{key:ComponentKey}}
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct DeclaredContact {pub from:ContactEndpoint,pub to:ContactEndpoint}
/// Contact links are source declarations; no weld volume, load path, or contact is verified.
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct JointDefinition {pub family:JointFamily,pub scope:JointGeometryScope,#[serde(deserialize_with="unique_set")] pub members:BTreeSet<ConnectedMemberRef>,pub parameters:JointParameters,pub preparations:Vec<MemberPreparation>,pub contacts:Vec<DeclaredContact>,pub provenance:Provenance}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct JointInstance {pub id:JointId,pub definition:JointDefinition,pub created_source:JointEditSource,pub updated_source:JointEditSource}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct JointSet {pub schema_version:u32,pub revision:u64,#[serde(deserialize_with="unique_map")] pub joints:BTreeMap<JointId,JointInstance>}
impl Default for JointSet {fn default()->Self{Self{schema_version:1,revision:0,joints:BTreeMap::new()}}}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="SCREAMING_SNAKE_CASE",deny_unknown_fields)] pub enum JointCommand {Generate{definition:JointDefinition},UpdateParameters{id:JointId,parameters:JointParameters},PrepareMemberEnd{id:JointId,preparation:MemberPreparation},Remove{id:JointId}}
fn source_ok(s:&JointEditSource)->bool {s.operation_id>0&&s.revision>0&&uuid_ok(&s.document_uuid)}
fn uuid_ok(s:&str)->bool {s.len()==36&&s.bytes().enumerate().all(|(i,b)|if [8,13,18,23].contains(&i){b==b'-'}else{b.is_ascii_digit()||(b'a'..=b'f').contains(&b)})&&s!="00000000-0000-0000-0000-000000000000"}
fn finite(v:f64)->bool {v.is_finite()&&v.abs()<=1_000_000.0}
fn valid_prov(p:&Provenance)->bool {match p {Provenance::Synthetic{note}=>!note.trim().is_empty()&&note.len()<=1024,Provenance::Manual{reference}=>!reference.trim().is_empty()&&reference.len()<=1024}}
fn check_frame(f:&JointFrameBinding,m:&BTreeSet<ConnectedMemberRef>)->Result<(),JointError>{if !m.contains(&f.anchor.member){return Err(invalid("frame anchor is not a declared member"))}Ok(())}
fn validate_definition(d:&JointDefinition)->Result<(),JointError>{
 if d.members.is_empty()||d.members.len()>32||d.preparations.len()>64||d.parameters.components.len()>64||!valid_prov(&d.provenance)||d.contacts.is_empty()||d.contacts.len()>128{return Err(invalid("joint limits, provenance or declared contact scope"))}
 for p in &d.preparations {if !d.members.contains(&p.target.member){return Err(invalid("preparation target is not declared"))}check_frame(&p.plane.frame,&d.members)?;if !p.plane.point_mm.iter().chain(p.plane.normal.iter()).all(|x|finite(*x))||!finite(p.clearance_mm)||p.clearance_mm<0.0||!finite(p.overrun_mm)||p.overrun_mm<0.0||!valid_prov(&p.provenance){return Err(invalid("invalid preparation"))}}
 for c in d.parameters.components.values(){match c {JointComponentDefinition::Plate{prism}|JointComponentDefinition::Gusset{prism}=>{check_frame(&prism.frame,&d.members)?;if prism.polygon_mm.len()<3||prism.polygon_mm.len()>128||!prism.origin_mm.iter().chain(prism.polygon_mm.iter().flatten()).all(|x|finite(*x))||!finite(prism.thickness_mm)||prism.thickness_mm<=0.0||!valid_prov(&prism.provenance)||!valid_plate_axes(prism.axes_local){return Err(invalid("invalid plate or basis"))}},JointComponentDefinition::Unsupported{operation}=>{if operation.is_empty()||operation.len()>128{return Err(invalid("invalid unsupported operation"))}}}}
 let endpoint_exists=|e:&ContactEndpoint|match e {ContactEndpoint::Member{member}=>d.members.contains(member),ContactEndpoint::Component{key}=>d.parameters.components.contains_key(key)};
 let mut links=BTreeSet::new();for c in &d.contacts {if c.from==c.to||!endpoint_exists(&c.from)||!endpoint_exists(&c.to){return Err(invalid("invalid declared contact endpoint"))}let key=if c.from<c.to{(c.from.clone(),c.to.clone())}else{(c.to.clone(),c.from.clone())};if !links.insert(key){return Err(invalid("duplicate declared contact"))}}
 Ok(())
}
pub fn validate_joint_set(s:&JointSet)->Result<(),JointError>{if s.schema_version!=1||s.joints.len()>1024||s.joints.values().map(|j|j.definition.preparations.len()).sum::<usize>()>4096||s.joints.values().map(|j|j.definition.parameters.components.len()).sum::<usize>()>4096{return Err(invalid("joint schema or limit"))}for (id,j) in &s.joints {if *id!=j.id||!source_ok(&j.created_source)||!source_ok(&j.updated_source)||j.created_source.operation_id!=id.0||j.created_source.document_uuid!=j.updated_source.document_uuid||j.created_source.revision>j.updated_source.revision||j.created_source.operation_id>j.updated_source.operation_id||j.updated_source.revision>s.revision{return Err(invalid("invalid joint identity or source"))}validate_definition(&j.definition)?}Ok(())}
pub fn apply_joint_command(before:&JointSet,cmd:&JointCommand,source:&JointEditSource)->Result<JointSet,JointError>{validate_joint_set(before)?;if !source_ok(source)||source.revision<=before.revision||before.joints.values().any(|j|j.updated_source.operation_id>=source.operation_id||j.created_source.document_uuid!=source.document_uuid){return Err(invalid("invalid edit source"))}let mut s=before.clone();match cmd {JointCommand::Generate{definition}=>{let id=JointId::new(source.operation_id)?;if s.joints.contains_key(&id){return Err(invalid("joint id already exists"))}validate_definition(definition)?;s.joints.insert(id,JointInstance{id,definition:definition.clone(),created_source:source.clone(),updated_source:source.clone()});},JointCommand::UpdateParameters{id,parameters}=>{let j=s.joints.get_mut(id).ok_or_else(||invalid("missing joint"))?;if j.definition.parameters.components.len()!=parameters.components.len() || j.definition.parameters.components.iter().any(|(k,v)| parameters.components.get(k).map_or(true,|n|std::mem::discriminant(v)!=std::mem::discriminant(n))){return Err(invalid("component topology and semantic slots require replacement joint"))}j.definition.parameters=parameters.clone();j.updated_source=source.clone();},JointCommand::PrepareMemberEnd{id,preparation}=>{let j=s.joints.get_mut(id).ok_or_else(||invalid("missing joint"))?;j.definition.preparations.push(preparation.clone());j.updated_source=source.clone();},JointCommand::Remove{id}=>{s.joints.remove(id).ok_or_else(||invalid("missing joint"))?;}}s.revision=source.revision;validate_joint_set(&s)?;Ok(s)}

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct JointSnapshotSource {pub document_uuid:String,pub document_revision:u64,pub configurator_operation_id:u64,pub configurator_revision:u64,pub building_id:SemanticId,pub config_fingerprint:String,pub input_fingerprint:String,pub graph_fingerprint:String}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct ResolvedFoundationSource {pub foundation_id:String,pub fingerprint:String}
pub struct JointSource<'a> {pub stamp:JointSnapshotSource,pub building:&'a BuildingConfig,pub generated:&'a GeneratedBuilding,pub foundations:&'a [ResolvedFoundationSource]}
#[derive(Clone,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)] pub struct JointGeometryOptions {}
#[derive(Clone,Debug,PartialEq,Serialize)] pub struct Bounds3 {pub min:[f64;3],pub max:[f64;3]}
#[derive(Clone,Debug,PartialEq,Serialize)] pub struct BodyProvenance {pub joint_ids:BTreeSet<JointId>,pub description:String}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)] #[serde(rename_all="SCREAMING_SNAKE_CASE")] pub enum BodyGeometryStatus {ConstructedTriangleMesh}
#[derive(Clone,Debug,PartialEq,Serialize)] pub struct PhysicalBody {pub vertices_m:Vec<[f64;3]>,pub triangles:Vec<[u32;3]>,pub bounds_m:Bounds3,pub geometry_fingerprint:String,pub provenance:BodyProvenance,pub geometry_status:BodyGeometryStatus}
#[derive(Clone,Debug,PartialEq,Serialize)] pub struct PreparedMemberBody {pub member:ConnectedMemberRef,pub body:PhysicalBody}
#[derive(Clone,Debug,PartialEq,Serialize)] pub struct JointIssue {pub joint_id:JointId,pub code:String,pub message:String}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)] #[serde(rename_all="SCREAMING_SNAKE_CASE")] pub enum ContactStatus {NotVerified}
#[derive(Clone,Debug,PartialEq,Serialize)] pub struct JointContactDeclaration {pub joint_id:JointId,pub contact:DeclaredContact,pub status:ContactStatus}
#[derive(Clone,Debug,PartialEq,Serialize)] pub struct JointGeometrySnapshot {pub source:JointSnapshotSource,pub contact_declarations:Vec<JointContactDeclaration>,pub prepared_members:Vec<PreparedMemberBody>,pub components:BTreeMap<JointComponentId,PhysicalBody>,pub issues:Vec<JointIssue>,pub geometry_fingerprint:String,pub snapshot_fingerprint:String}
const EPS:f64=1.0e-9;
const ALGORITHM:&str="km-i-plane-prism-v1-tol-1e-9m";
type V=[f64;3];
fn add(a:V,b:V)->V{[a[0]+b[0],a[1]+b[1],a[2]+b[2]]} fn sub(a:V,b:V)->V{[a[0]-b[0],a[1]-b[1],a[2]-b[2]]} fn mul(a:V,s:f64)->V{[a[0]*s,a[1]*s,a[2]*s]} fn dot(a:V,b:V)->f64{a[0]*b[0]+a[1]*b[1]+a[2]*b[2]} fn cross(a:V,b:V)->V{[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]} fn norm(a:V)->Result<V,JointError>{let n=dot(a,a).sqrt();if !n.is_finite()||n<EPS{return Err(geom("degenerate direction"))}Ok(mul(a,1.0/n))}
#[derive(Clone,Copy)] struct Frame {origin:V,u:V,v:V,e:V,length:f64}
fn frame(source:&JointSource<'_>,r:&MemberEndRef)->Result<Frame,JointError>{
 if r.member.building_id!=source.building.id {return Err(invalid("cross-building member"))}
 let m=source.generated.members.get(&r.member.member_id).ok_or_else(||JointError::MissingReference{entity:"member".into(),id:r.member.member_id.to_string()})?;
 let a=source.generated.nodes.get(&m.start).ok_or_else(||invalid("missing member start"))?.position_m;
 let b=source.generated.nodes.get(&m.end).ok_or_else(||invalid("missing member end"))?.position_m;
 if !a.iter().chain(b.iter()).all(|x|finite(*x)){return Err(geom("nonfinite node"))}let delta=sub(b,a);let length=dot(delta,delta).sqrt();let e=norm(delta)?;let v=norm(sub(m.local_y_reference,mul(e,dot(m.local_y_reference,e))))?;let u=norm(cross(v,e))?;
 Ok(Frame{origin:if r.end==MemberEnd::Start{a}else{b},u,v,e,length})
}
fn local(f:Frame,x:V)->V{add(add(mul(f.u,x[0]),mul(f.v,x[1])),mul(f.e,x[2]))}
fn hash<T:Serialize>(v:&T)->Result<String,JointError>{let bytes=serde_json::to_vec(v).map_err(|e|invalid(e.to_string()))?;Ok(format!("{:x}",Sha256::digest(bytes)))}
fn orient(a:[f64;2],b:[f64;2],c:[f64;2])->f64{(b[0]-a[0])*(c[1]-a[1])-(b[1]-a[1])*(c[0]-a[0])}
fn earclip(p:&[[f64;2]])->Result<Vec<[u32;3]>,JointError>{
 let n=p.len();if n<3||n>128{return Err(geom("polygon vertex limit"))}let area=(0..n).map(|i|p[i][0]*p[(i+1)%n][1]-p[(i+1)%n][0]*p[i][1]).sum::<f64>();if !area.is_finite()||area<=EPS*EPS{return Err(geom("polygon must be CCW with positive area"))}
 // Explicitly reject crossings and touching nonadjacent edges.
 for i in 0..n {for j in i+1..n {if j==i+1||(i==0&&j==n-1){continue}let a=p[i];let b=p[(i+1)%n];let c=p[j];let d=p[(j+1)%n];let (x,y,z,w)=(orient(a,b,c),orient(a,b,d),orient(c,d,a),orient(c,d,b));if x*y<=0.0&&z*w<=0.0 && a[0].min(b[0])<=c[0].max(d[0])+EPS && c[0].min(d[0])<=a[0].max(b[0])+EPS && a[1].min(b[1])<=c[1].max(d[1])+EPS && c[1].min(d[1])<=a[1].max(b[1])+EPS {return Err(geom("polygon edges intersect or touch"))}}}
 let mut ids:(Vec<usize>)=(0..n).collect();let mut tris=Vec::new();while ids.len()>3 {let mut ear=None;for k in 0..ids.len(){let (a,b,c)=(ids[(k+ids.len()-1)%ids.len()],ids[k],ids[(k+1)%ids.len()]);if orient(p[a],p[b],p[c])<=EPS*EPS{continue}let contains=ids.iter().copied().filter(|q|*q!=a&&*q!=b&&*q!=c).any(|q|orient(p[a],p[b],p[q])>=-EPS*EPS&&orient(p[b],p[c],p[q])>=-EPS*EPS&&orient(p[c],p[a],p[q])>=-EPS*EPS);if !contains{ear=Some((k,[a as u32,b as u32,c as u32]));break}}let (k,t)=ear.ok_or_else(||geom("degenerate or non-simple polygon"))?;tris.push(t);ids.remove(k);}if orient(p[ids[0]],p[ids[1]],p[ids[2]])<=EPS*EPS{return Err(geom("degenerate final ear"))}tris.push([ids[0] as u32,ids[1] as u32,ids[2] as u32]);Ok(tris)
}
fn mesh(ring:&[[f64;2]],a:Vec<V>,b:Vec<V>,owners:BTreeSet<JointId>,description:String)->Result<PhysicalBody,JointError>{let n=ring.len();let caps=earclip(ring)?;if a.len()!=n||b.len()!=n{return Err(geom("ring count mismatch"))}let mut vertices=a;vertices.extend(b);let mut triangles=Vec::new();for [x,y,z] in caps{triangles.push([z,y,x]);triangles.push([x+n as u32,y+n as u32,z+n as u32]);}for i in 0..n{let j=(i+1)%n;triangles.push([i as u32,j as u32,(j+n) as u32]);triangles.push([i as u32,(j+n) as u32,(i+n) as u32]);}
 let mut edges:BTreeMap<(u32,u32),(usize,i32)>=BTreeMap::new();let mut volume=0.0;let origin=vertices[0];for t in &triangles{let [x,y,z]=*t;let (a,b,c)=(vertices[x as usize],vertices[y as usize],vertices[z as usize]);if dot(cross(sub(b,a),sub(c,a)),cross(sub(b,a),sub(c,a))).sqrt()<=EPS*EPS{return Err(geom("degenerate triangle"))}volume+=dot(sub(a,origin),cross(sub(b,origin),sub(c,origin)))/6.0;for (p,q) in [(x,y),(y,z),(z,x)]{let key=(p.min(q),p.max(q));let v=edges.entry(key).or_insert((0,0));v.0+=1;v.1+=if p<q{1}else{-1};}}if edges.values().any(|x|*x!=(2,0))||!volume.is_finite()||volume<=EPS*EPS*EPS{return Err(geom("mesh topology or volume"))}
 let mut lo=[f64::INFINITY;3];let mut hi=[f64::NEG_INFINITY;3];for p in &vertices{for k in 0..3{if !finite(p[k]){return Err(geom("unbounded vertex"))}lo[k]=lo[k].min(p[k]);hi[k]=hi[k].max(p[k]);}}let fingerprint=hash(&(ALGORITHM,&vertices,&triangles))?;Ok(PhysicalBody{vertices_m:vertices,triangles,bounds_m:Bounds3{min:lo,max:hi},geometry_fingerprint:fingerprint,provenance:BodyProvenance{joint_ids:owners,description},geometry_status:BodyGeometryStatus::ConstructedTriangleMesh})}
fn plate(source:&JointSource<'_>,p:&PlatePrism,id:JointId)->Result<PhysicalBody,JointError>{if !source.generated.materials.iter().any(|m|m.id==p.material_id){return Err(JointError::MissingReference{entity:"material".into(),id:p.material_id.to_string()})}let f=frame(source,&p.frame.anchor)?;let o=add(f.origin,local(f,mul(p.origin_mm,0.001)));let ring:Vec<_>=p.polygon_mm.iter().map(|p|[p[0]*0.001,p[1]*0.001]).collect();let [u,v,n]=p.axes_local.map(|axis|local(f,axis));let a=ring.iter().map(|p|add(o,add(mul(u,p[0]),mul(v,p[1])))).collect::<Vec<_>>();let b=a.iter().map(|x|add(*x,mul(n,p.thickness_mm*0.001))).collect();mesh(&ring,a,b,BTreeSet::from([id]),format!("plate material {}; recipe_sha256 {}",p.material_id,hash(p)?))}
fn member_body(source:&JointSource<'_>,r:&ConnectedMemberRef,preps:&[(JointId,&MemberPreparation)])->Result<PhysicalBody,JointError>{
 let m=source.generated.members.get(&r.member_id).ok_or_else(||invalid("missing prepared member"))?;let f=frame(source,&MemberEndRef{member:r.clone(),end:MemberEnd::Start})?;
 let profile=source.generated.profiles.iter().find(|p|p.id==m.profile_id).ok_or_else(||invalid("missing profile"))?;if profile.physical_admission.is_none(){return Err(JointError::PhysicalProfileMissing{member_id:r.member_id.to_string()})}structural_configurator::validate_physical_profile_admission(profile).map_err(|e|invalid(e.to_string()))?;let p=profile.visualization.as_ref().ok_or_else(||invalid("missing profile dimensions"))?;let (w,h,t,g)=(p.width_m/2.0,p.depth_m/2.0,p.web_thickness_m/2.0,p.flange_thickness_m);if ![w,h,t,g].iter().all(|v|v.is_finite()&&*v>EPS)||t>=w||2.0*g>=2.0*h{return Err(geom("invalid I profile"))}
 let ring=vec![[-w,-h],[w,-h],[w,-h+g],[t,-h+g],[t,h-g],[w,h-g],[w,h],[-w,h],[-w,h-g],[-t,h-g],[-t,-h+g],[-w,-h+g]];
 let mut ends:[Option<&MemberPreparation>;2]=[None,None];let mut owners=BTreeSet::new();for (id,p) in preps{let i=if p.target.end==MemberEnd::Start{0}else{1};if ends[i].is_some(){return Err(JointError::PreparationConflict{member_id:r.member_id.to_string(),end:p.target.end})}ends[i]=Some(p);owners.insert(*id);}
 let mut rings=[Vec::new(),Vec::new()];let mut stations=[Vec::new(),Vec::new()];for end in 0..2{for q in &ring{let v=add(mul(f.u,q[0]),mul(f.v,q[1]));let t=if let Some(p)=ends[end]{let pf=frame(source,&p.plane.frame.anchor)?;let point=add(pf.origin,local(pf,mul(p.plane.point_mm,0.001)));let n=norm(local(pf,p.plane.normal))?;let denom=dot(n,f.e);if denom.abs()<1.0e-6{return Err(geom("cut plane not transverse"))}let raw=dot(n,sub(point,add(f.origin,v)))/denom;raw+if end==0{p.clearance_mm*0.001/denom.abs()}else{-p.clearance_mm*0.001/denom.abs()}}else if end==0{0.0}else{f.length};let start_over=ends[0].map_or(0.0,|p|p.overrun_mm*0.001);let end_over=ends[1].map_or(0.0,|p|p.overrun_mm*0.001);if t < -start_over-EPS||t>f.length+end_over+EPS{return Err(geom("cut outside explicit physical blank"))}stations[end].push(t);rings[end].push(add(add(f.origin,v),mul(f.e,t)));}}
 if stations[0].iter().zip(&stations[1]).any(|(a,b)|b-a<=EPS){return Err(geom("nonpositive retained span"))}mesh(&ring,std::mem::take(&mut rings[0]),std::mem::take(&mut rings[1]),owners,format!("member {}; profile {}; profile_sha256 {}; preparations_sha256 {}; analytical endpoints unchanged",r.member_id,m.profile_id,hash(profile)?,hash(&preps)?))
}
pub fn compile_joint_geometry(source:&JointSource<'_>,set:&JointSet,_options:&JointGeometryOptions)->Result<JointGeometrySnapshot,JointError>{
 validate_joint_set(set)?;let stamp=&source.stamp;if !uuid_ok(&stamp.document_uuid)||stamp.document_revision==0||stamp.configurator_operation_id==0||stamp.configurator_revision==0||stamp.configurator_revision>stamp.document_revision||stamp.building_id!=source.building.id||stamp.config_fingerprint!=source.generated.config_fingerprint||stamp.graph_fingerprint!=source.generated.graph_fingerprint||stamp.input_fingerprint.is_empty()||set.revision>stamp.document_revision{return Err(invalid("invalid source stamp"))}structural_configurator::validate_generated_binding(source.building,source.generated).map_err(|e|invalid(e.to_string()))?;
 let mut grouped:BTreeMap<ConnectedMemberRef,Vec<(JointId,&MemberPreparation)>>=BTreeMap::new();let mut components=BTreeMap::new();let mut issues=Vec::new();let mut contact_declarations=Vec::new();
 for (id,j) in &set.joints {if j.created_source.document_uuid!=stamp.document_uuid||j.updated_source.document_uuid!=stamp.document_uuid{return Err(invalid("joint document mismatch"))}match (j.definition.family,j.definition.scope){(JointFamily::Km01,JointGeometryScope::Km01PlateContactPartial)|(JointFamily::Km05,JointGeometryScope::Km05GussetPlanar)|(JointFamily::Km07,JointGeometryScope::Km07EavePlanar)|(JointFamily::Km08,JointGeometryScope::Km08RidgePlanar)=>{},_=>return Err(unsupported("family or scope"))};let required=if matches!(j.definition.family,JointFamily::Km07|JointFamily::Km08){2}else{1};let distinct:BTreeSet<_>=j.definition.preparations.iter().map(|p|&p.target.member).collect();if distinct.len()<required||j.definition.parameters.components.is_empty()||!j.definition.parameters.components.values().any(|c|match j.definition.family {JointFamily::Km05=>matches!(c,JointComponentDefinition::Gusset{..}),_=>matches!(c,JointComponentDefinition::Plate{..})}){return Err(unsupported("scope requires distinct prepared members and specified plate type"))}for r in &j.definition.members{frame(source,&MemberEndRef{member:r.clone(),end:MemberEnd::Start})?;let m=source.generated.members.get(&r.member_id).ok_or_else(||invalid("missing member"))?;let p=source.generated.profiles.iter().find(|p|p.id==m.profile_id).ok_or_else(||invalid("missing profile"))?;if p.physical_admission.is_none(){return Err(JointError::PhysicalProfileMissing{member_id:r.member_id.to_string()})}structural_configurator::validate_physical_profile_admission(p).map_err(|e|invalid(e.to_string()))?;}for c in &j.definition.contacts {contact_declarations.push(JointContactDeclaration{joint_id:*id,contact:c.clone(),status:ContactStatus::NotVerified});}for p in &j.definition.preparations{grouped.entry(p.target.member.clone()).or_default().push((*id,p));}for (key,c) in &j.definition.parameters.components{let body=match c{JointComponentDefinition::Plate{prism}|JointComponentDefinition::Gusset{prism}=>plate(source,prism,*id)?,JointComponentDefinition::Unsupported{operation}=>return Err(unsupported(operation))};components.insert(JointComponentId::new(*id,key.clone()),body);}issues.push(JointIssue{joint_id:*id,code:"CONTACT_AND_CAPACITY_NOT_VERIFIED".into(),message:"Declared contact scope is unverified; no weld volume, connection stiffness, load path or capacity is established.".into()});}
 let mut prepared_members=Vec::new();for (r,p) in grouped{let body=member_body(source,&r,&p)?;prepared_members.push(PreparedMemberBody{member:r,body});}let member_hashes:Vec<_>=prepared_members.iter().map(|p|(&p.member,&p.body.geometry_fingerprint)).collect();let component_hashes:Vec<_>=components.iter().map(|(id,b)|(id,&b.geometry_fingerprint)).collect();let geometry_fingerprint=hash(&(ALGORITHM,member_hashes,component_hashes))?;let snapshot_fingerprint=hash(&(ALGORITHM,stamp,set,source.foundations,&geometry_fingerprint))?;Ok(JointGeometrySnapshot{source:stamp.clone(),contact_declarations,prepared_members,components,issues,geometry_fingerprint,snapshot_fingerprint})
}


#[cfg(test)] mod tests {
 use super::*;
 use structural_configurator::{fixture,FixtureKind,generate_building,ProfileVisual,PhysicalProfileAdmission,PhysicalProfileShape,PhysicalProfileDimensionSource,PhysicalProfileAdmissionScope,physical_profile_dimensions_fingerprint};
 fn prov()->Provenance{Provenance::Synthetic{note:"synthetic test only".into()}}
 fn signed_volume(body:&PhysicalBody)->f64 {let o=body.vertices_m[0];body.triangles.iter().map(|t|{let a=sub(body.vertices_m[t[0] as usize],o);let b=sub(body.vertices_m[t[1] as usize],o);let c=sub(body.vertices_m[t[2] as usize],o);dot(a,cross(b,c))/6.0}).sum()}
 #[test] fn canonical_ids_and_duplicate_keys() {
  let id=JointId::new(42).unwrap();assert_eq!(serde_json::to_string(&id).unwrap(),"\"42\"");assert!(serde_json::from_str::<JointId>("\"042\"").is_err());assert!(serde_json::from_str::<JointId>("42").is_err());
  let c=JointComponentId::new(id,ComponentKey::new("gusset").unwrap());assert_eq!(serde_json::to_string(&c).unwrap(),"\"42/gusset\"");assert!(serde_json::from_str::<JointComponentId>("\"42/a/b\"").is_err());
  #[derive(Deserialize)] struct MapTest {#[serde(deserialize_with="unique_map")] m:BTreeMap<String,u32>} assert!(serde_json::from_str::<MapTest>(r#"{"m":{"one":1,"one":2}}"#).is_err());
 }
 #[test] fn polygon_rejects_self_intersection_and_degenerate() {assert!(earclip(&[[0.,0.],[1.,1.],[0.,1.],[1.,0.]]).is_err());assert!(earclip(&[[0.,0.],[1.,0.],[2.,0.]]).is_err());}
 fn synthetic_cut(e:V,reference:V,normal:V,point:V,overrun:f64,expected:f64){
  let mut b=fixture(FixtureKind::SteppedConnected);let visual=ProfileVisual{width_m:0.2,depth_m:0.3,web_thickness_m:0.012,flange_thickness_m:0.02};b.profiles[0].visualization=Some(visual.clone());let pp=b.profiles[0].provenance.clone();b.profiles[0].physical_admission=Some(PhysicalProfileAdmission{shape:PhysicalProfileShape::IdealizedIWithoutFillets,dimension_source:PhysicalProfileDimensionSource::ExistingVisualization,dimensions_fingerprint:physical_profile_dimensions_fingerprint(&visual),provenance:pp,scope:PhysicalProfileAdmissionScope::GeometryOnly});
  let mut g=generate_building(&b).unwrap();let id=g.members.keys().next().unwrap().clone();let (a,z)={let m=g.members.get_mut(&id).unwrap();m.local_y_reference=reference;(m.start.clone(),m.end.clone())};g.nodes.get_mut(&a).unwrap().position_m=[0.;3];g.nodes.get_mut(&z).unwrap().position_m=e;
  let mr=ConnectedMemberRef{building_id:b.id.clone(),member_id:id};let er=MemberEndRef{member:mr.clone(),end:MemberEnd::Start};let stamp=JointSnapshotSource{document_uuid:"00000000-0000-0000-0000-000000000001".into(),document_revision:1,configurator_operation_id:1,configurator_revision:1,building_id:b.id.clone(),config_fingerprint:g.config_fingerprint.clone(),input_fingerprint:"synthetic".into(),graph_fingerprint:g.graph_fingerprint.clone()};let source=JointSource{stamp,building:&b,generated:&g,foundations:&[]};let f=frame(&source,&er).unwrap();let in_frame=|x:V|[dot(x,f.u),dot(x,f.v),dot(x,f.e)];let p=MemberPreparation{target:er.clone(),plane:PlaneRecipe{frame:JointFrameBinding{anchor:er},point_mm:mul(in_frame(point),1000.),normal:in_frame(normal)},clearance_mm:0.,overrun_mm:overrun,provenance:prov()};let result=member_body(&source,&mr,&[(JointId::new(1).unwrap(),&p)]).unwrap();assert!((signed_volume(&result)-expected).abs()<1e-9,"{} vs {}",signed_volume(&result),expected);
  let mut conflict=p.clone();conflict.clearance_mm=1.;assert!(matches!(member_body(&source,&mr,&[(JointId::new(1).unwrap(),&p),(JointId::new(2).unwrap(),&conflict)]),Err(JointError::PreparationConflict{..}))); if overrun>0. {let mut no_overrun=p.clone();no_overrun.overrun_mm=0.;assert!(member_body(&source,&mr,&[(JointId::new(1).unwrap(),&no_overrun)]).is_err());} let mut other=p.clone();other.target.end=MemberEnd::End;other.plane.point_mm=[0.,0.,900.];other.plane.normal=[0.,0.,1.];other.overrun_mm=0.;let both=member_body(&source,&mr,&[(JointId::new(1).unwrap(),&p),(JointId::new(2).unwrap(),&other)]).unwrap();assert!((signed_volume(&both)-(expected-0.001112)).abs()<1e-9);
 }
 #[test] fn whole_assembly_uses_current_bound_frame_and_typed_contacts() {
  use structural_configurator::{MemberRole,RoofHeightUpdate,set_section_eave};
  let mut b=fixture(FixtureKind::SteppedConnected);
  let visual=ProfileVisual{width_m:0.2,depth_m:0.3,web_thickness_m:0.012,flange_thickness_m:0.02};
  let pp=b.profiles[0].provenance.clone();b.profiles[0].visualization=Some(visual.clone());
  b.profiles[0].physical_admission=Some(PhysicalProfileAdmission{shape:PhysicalProfileShape::IdealizedIWithoutFillets,dimension_source:PhysicalProfileDimensionSource::ExistingVisualization,dimensions_fingerprint:physical_profile_dimensions_fingerprint(&visual),provenance:pp,scope:PhysicalProfileAdmissionScope::GeometryOnly});
  let g=generate_building(&b).unwrap();structural_configurator::validate_generated_binding(&b,&g).unwrap();
  // Columns are split at wall-girt levels: segment 0 ends at z=4, which is
  // unaffected by an eave height change. Select an A-only eave segment, so the
  // chosen anchor is known independently to move from z=7 to z=8.
  let m=g.members.values().find(|m|m.role==MemberRole::Column&&m.owners.len()==1&&m.owners.iter().any(|o|o.as_str()=="A")&&[&m.start,&m.end].iter().all(|id|g.nodes[*id].position_m[0].abs()<1e-9)&&[&m.start,&m.end].iter().any(|id|(g.nodes[*id].position_m[2]-7.0).abs()<1e-9)).expect("independent section A eave column segment");
  let member=ConnectedMemberRef{building_id:b.id.clone(),member_id:m.id.clone()};
  let end=if g.nodes[&m.end].position_m[2]>g.nodes[&m.start].position_m[2]{MemberEnd::End}else{MemberEnd::Start};
  let anchor=MemberEndRef{member:member.clone(),end};let binding=JointFrameBinding{anchor:anchor.clone()};
  let key=ComponentKey::new("base_plate").unwrap();let prism=PlatePrism{frame:binding.clone(),axes_local:[[0.,1.,0.],[0.,0.,1.],[1.,0.,0.]],origin_mm:[0.,0.,0.],polygon_mm:vec![[-100.,-50.],[100.,-50.],[100.,50.],[-100.,50.]],thickness_mm:10.,material_id:m.material_id.clone(),provenance:prov()};
  let prep=MemberPreparation{target:anchor.clone(),plane:PlaneRecipe{frame:binding,point_mm:[0.,0.,0.],normal:[0.,0.,1.]},clearance_mm:0.,overrun_mm:0.,provenance:prov()};
  let mut parameters=JointParameters{components:BTreeMap::new()};parameters.components.insert(key.clone(),JointComponentDefinition::Plate{prism:prism.clone()});
  let contact=DeclaredContact{from:ContactEndpoint::Member{member:member.clone()},to:ContactEndpoint::Component{key:key.clone()}};
  let definition=JointDefinition{family:JointFamily::Km01,scope:JointGeometryScope::Km01PlateContactPartial,members:BTreeSet::from([member.clone()]),parameters,preparations:vec![prep],contacts:vec![contact.clone()],provenance:prov()};
  let uuid="00000000-0000-0000-0000-000000000001".to_string();let edit=JointEditSource{operation_id:2,document_uuid:uuid.clone(),revision:2};
  let set=apply_joint_command(&JointSet::default(),&JointCommand::Generate{definition:definition.clone()},&edit).unwrap();
  let stamp=|building:&BuildingConfig,generated:&GeneratedBuilding,revision:u64|JointSnapshotSource{document_uuid:uuid.clone(),document_revision:revision,configurator_operation_id:1,configurator_revision:1,building_id:building.id.clone(),config_fingerprint:generated.config_fingerprint.clone(),input_fingerprint:"synthetic-input".into(),graph_fingerprint:generated.graph_fingerprint.clone()};
  let source=JointSource{stamp:stamp(&b,&g,2),building:&b,generated:&g,foundations:&[]};
  let snap=compile_joint_geometry(&source,&set,&JointGeometryOptions::default()).unwrap();assert_eq!(snap.contact_declarations.len(),1);assert_eq!(snap.contact_declarations[0].contact,contact);assert_eq!(snap.contact_declarations[0].status,ContactStatus::NotVerified);
  let body=snap.components.get(&JointComponentId::new(JointId::new(2).unwrap(),key.clone())).unwrap();let delta=sub(body.vertices_m[4],body.vertices_m[0]);let f=frame(&source,&anchor).unwrap();assert!(dot(sub(delta,mul(f.u,0.01)),sub(delta,mul(f.u,0.01)))<1e-20);assert!((signed_volume(body)-0.0002).abs()<1e-12);
  let mut bad=definition.clone();bad.contacts[0].to=ContactEndpoint::Component{key:ComponentKey::new("unknown").unwrap()};assert!(validate_definition(&bad).is_err());
  let mut bad_axes=definition.clone();if let JointComponentDefinition::Plate{prism}=bad_axes.parameters.components.get_mut(&key).unwrap(){prism.axes_local[2]=[0.,0.,-1.];}assert!(validate_definition(&bad_axes).is_err());
  let mut encoded=serde_json::to_value(&prism).unwrap();encoded.as_object_mut().unwrap().remove("axes_local");let defaulted:PlatePrism=serde_json::from_value(encoded).unwrap();assert_eq!(defaulted.axes_local,identity_axes());
  let mut missing_profile=b.clone();let mut profile=missing_profile.profiles[0].clone();profile.id=SemanticId::new("unadmitted-profile").unwrap();profile.physical_admission=None;missing_profile.sections[0].members.brace.profile_id=profile.id.clone();missing_profile.profiles.push(profile);let gm=generate_building(&missing_profile).unwrap();let unadmitted=gm.members.values().find(|m|m.role==MemberRole::Brace&&m.owners.iter().any(|o|o.as_str()=="A")).unwrap();let mut missing_def=definition.clone();missing_def.members.insert(ConnectedMemberRef{building_id:missing_profile.id.clone(),member_id:unadmitted.id.clone()});let missing_set=apply_joint_command(&JointSet::default(),&JointCommand::Generate{definition:missing_def},&edit).unwrap();let sm=JointSource{stamp:stamp(&missing_profile,&gm,2),building:&missing_profile,generated:&gm,foundations:&[]};assert!(matches!(compile_joint_geometry(&sm,&missing_set,&JointGeometryOptions::default()),Err(JointError::PhysicalProfileMissing{..})));
  let original_anchor_origin=frame(&source,&anchor).unwrap().origin;assert!((original_anchor_origin[2]-7.0).abs()<1e-9);
  set_section_eave(&mut b,"A",8.,RoofHeightUpdate::PreserveRise).unwrap();let g2=generate_building(&b).unwrap();structural_configurator::validate_generated_binding(&b,&g2).unwrap();let source2=JointSource{stamp:stamp(&b,&g2,3),building:&b,generated:&g2,foundations:&[]};
  let anchor_shift=sub(frame(&source2,&anchor).unwrap().origin,original_anchor_origin);assert!(anchor_shift[0].abs()<1e-9&&anchor_shift[1].abs()<1e-9&&(anchor_shift[2]-1.0).abs()<1e-9,"anchor shift: {anchor_shift:?}");
  let snap2=compile_joint_geometry(&source2,&set,&JointGeometryOptions::default()).unwrap();let body2=snap2.components.get(&JointComponentId::new(JointId::new(2).unwrap(),key)).unwrap();assert_eq!(body.vertices_m.len(),body2.vertices_m.len());for (before,after) in body.vertices_m.iter().zip(&body2.vertices_m){let shift=sub(*after,*before);assert!((shift[2]-1.).abs()<1e-8&&shift[0].abs()<1e-8&&shift[1].abs()<1e-8,"plate vertex shift: {shift:?}");}
 }
 #[test] fn synthetic_km05_gusset_oblique_cut(){synthetic_cut([0.,0.6,0.8],[1.,0.,0.],[0.,1.,0.],[0.,0.16,0.],0.,0.008154666666666667)}
 #[test] fn synthetic_km07_eave_oblique_cut(){synthetic_cut([0.,0.8,0.6],[1.,0.,0.],[0.,1.,0.],[0.,0.16,0.],0.,0.008896)}
 #[test] fn synthetic_km08_ridge_oblique_overrun(){synthetic_cut([-0.8,0.,0.6],[0.,1.,0.],[1.,0.,0.],[-0.005,0.,0.],70.,0.0110505);synthetic_cut([0.8,0.,0.6],[0.,1.,0.],[1.,0.,0.],[0.005,0.,0.],70.,0.0110505)}
}
