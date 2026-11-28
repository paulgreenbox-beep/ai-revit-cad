"""Black-box CLI acceptance for the isolated SYNTHETIC direct-render fixture.

Uses subprocesses, literal fixture invariants and independent artifact checks.
Does not invoke the production geometry generator as an expected-value oracle.
Every attempt is new; existing artifacts are never replaced or removed.
"""
from __future__ import annotations
import argparse, copy, importlib.util, itertools, json, math, os, subprocess
from pathlib import Path

spec = importlib.util.spec_from_file_location('output_checks', Path(__file__).with_name('verify-direct-output.py'))
checks = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checks)

def dump(path, value):
    with path.open('x', encoding='utf-8') as stream:
        json.dump(value, stream, indent=2)

def load(path):
    return json.loads(path.read_text(encoding='utf-8'))

def verify_fit(model, bounds):
    """Independent orthographic projection of all eight target AABB corners."""
    camera=model['camera']; pose=camera['pose']
    low,high=checks.point(bounds['min']),checks.point(bounds['max'])
    center=[(a+b)/2 for a,b in zip(low,high)]
    assert all(abs(a-b)<1e-8 for a,b in zip(checks.point(pose['target']),center))
    def unit(v):
        norm=math.sqrt(sum(x*x for x in v)); assert norm>0
        return [x/norm for x in v]
    def cross(a,b):
        return [a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
    def dot(a,b): return sum(x*y for x,y in zip(a,b))
    eye=checks.point(pose['position'])
    forward=unit([b-a for a,b in zip(eye,center)])
    right=unit(cross(forward,checks.point(pose['up'])))
    up=unit(cross(right,forward))
    half=camera['orthographic_vertical_span_m']/2
    aspect=model['render_options']['width']/model['render_options']['height']
    for corner in itertools.product(*zip(low,high)):
        v=[a-b for a,b in zip(corner,eye)]
        assert abs(dot(v,right)/(half*aspect))<=1+1e-8
        assert abs(dot(v,up)/half)<=1+1e-8
        assert pose['near']-1e-8<=dot(v,forward)<=pose['far']+1e-8

def verify_flow(executable: Path, manifest: Path, root: Path):
    root.mkdir()  # Must not already exist.
    exe_hash = checks.sha(executable)
    manifest_hash = checks.sha(manifest)
    calls, results, requests = [], {}, {}
    env = dict(os.environ, CUDA_VISIBLE_DEVICES='-1')

    def invoke(args, name, success=True):
        argv = [str(executable), *map(str, args)]
        completed = subprocess.run(argv, capture_output=True, text=True, env=env, timeout=180)
        record = dict(argv=argv, returncode=completed.returncode, stdout=completed.stdout, stderr=completed.stderr)
        dump(root/f'{name}-process.json', record)
        calls.append(record)
        assert (completed.returncode == 0) == success, record
        return completed

    def run_request(name, request, success=True, output=None):
        path = root/f'{name}-request.json'
        dump(path, request)
        target = output or root/name
        invoke(['run', path, '--output', target, '--source-manifest', manifest], name, success)
        if not success:
            assert not target.exists(), 'rejected input published output'
            return
        receipt = load(target/'execution-receipt.json')
        assert receipt['request_sha256'] == checks.sha(path)
        assert receipt['executable_sha256'] == exe_hash
        assert receipt['compiled_source_manifest_sha256'] == manifest_hash
        assert receipt['runtime_manifest_supplied'] is True
        assert receipt['invocation'][1] == 'run'
        return target

    for name in ('before', 'after', 'height'):
        path = root/f'{name}-emitted.json'
        invoke(['emit-demo', name, path], f'emit-{name}')
        request = load(path); requests[name] = request
        target = run_request(name, request)
        assert load(target/'clashes.json')['report']['complete'] is True
        assert load(target/'execution-receipt.json')['clash_scope_complete'] is True
        results[name] = checks.verify(target, 8.0 if name == 'height' else 7.0, 4.2)

    def bundle(name):
        return load(root/name/'scene-manifest.json'), load(root/name/'clashes.json')

    before, before_c = bundle('before'); after, after_c = bundle('after'); height, height_c = bundle('height')
    def wall_pairs(report):
        return [f for f in report['findings_with_sources'] if
                any(f[f'source_{s}']['source']['domain'] == 'bim' for s in ('a','b'))]
    assert len(wall_pairs(before_c)) == 3
    assert all(f['result']['classification'] == 'penetration' for f in wall_pairs(before_c))
    assert not wall_pairs(after_c)
    assert before_c['classification_counts'].get('intentionaljoint', 0) > 0
    joints = [f for f in before_c['report']['findings'] if f['classification'] == 'intentional_joint']
    assert joints and all(f['underlying_classification'] in ('penetration','touching') for f in joints)
    assert all(j['source_node_id'] and 'SYNTHETIC_ASSUMPTION' in j['assumption'] for j in before_c['declared_joint_inputs'])

    def member_bindings(model, section):
        return {b['source']['semantic_id']: b for b in model['source']['objects'].values()
                if b['source']['domain']=='structural' and b['source']['kind']=='member' and b['sections']==[section]}
    b_after = member_bindings(after, 'B'); b_height = member_bindings(height, 'B')
    assert b_after and set(b_after)==set(b_height)
    assert all(b_after[k]['mesh_fingerprint']==b_height[k]['mesh_fingerprint'] for k in b_after)
    a_after = member_bindings(after, 'A'); a_height = member_bindings(height, 'A')
    assert set(a_after)==set(a_height)
    changed_a = sum(a_after[k]['mesh_fingerprint'] != a_height[k]['mesh_fingerprint'] for k in a_after)
    assert changed_a > 0
    assert len(after['model_observation']['configured_building']['generated']['members']) == 58
    # Literal geometry checks independent of mesh generation: all node XY stay
    # inside the corresponding 6x12 and 4x12 rectangles and their authored Z.
    configured = after['model_observation']['configured_building']
    for node in configured['generated']['nodes'].values():
        x,y,z = node['position_m']
        assert -1e-9<=x<=10+1e-9 and -1e-9<=y<=12+1e-9 and 99.8-1e-9<=z<=108.3+1e-9

    original = root/'after'/'project.native.json'
    original_hash = checks.sha(original)
    inspection = invoke(['inspect', original], 'inspect-after')
    identity = json.loads(inspection.stdout)
    reopen = copy.deepcopy(requests['after']); reopen['batches'] = []
    reopen['project'] = dict(kind='open', path=str(original), sha256=identity['sha256'],
        document_uuid=identity['document_uuid'], revision=identity['revision'], document_fingerprint=identity['document_fingerprint'])
    reopened = run_request('reopened', reopen)
    results['reopened'] = checks.verify(reopened, 7.0, 4.2)
    for name in ('scene.png','clashes.png','scene-object-ids.bin','clashes-object-ids.bin','plan.svg','project.native.json'):
        assert checks.sha(root/'after'/name) == checks.sha(reopened/name), name
    assert after_c['report']['input_fingerprint'] == load(reopened/'clashes.json')['report']['input_fingerprint']
    assert load(root/'after'/'execution-receipt.json')['process_id'] != load(reopened/'execution-receipt.json')['process_id']
    assert checks.sha(original)==original_hash

    conservative=copy.deepcopy(reopen)
    conservative['clashes']['geometry_scope']='conservative_source_geometry'
    conservative['clashes']['explicit_joints']=[]
    conservative_out=run_request('conservative-mesh-quality',conservative)
    conservative_c=load(conservative_out/'clashes.json')
    assert conservative_c['report']['complete'] is False
    assert conservative_c['classification_counts'].get('penetration',0)==0
    assert conservative_c['classification_counts'].get('unverified',0)>0

    hidden = copy.deepcopy(reopen)
    wall_source = next(b['source'] for b in after['source']['objects'].values() if b['source']['domain']=='bim')
    # Use the pre-correction project to retain the known three penetrations.
    pre_original=root/'before'/'project.native.json'
    pre_hash=checks.sha(pre_original)
    pre_identity = json.loads(invoke(['inspect', pre_original], 'inspect-before').stdout)
    hidden['project'] = dict(kind='open',path=str(root/'before'/'project.native.json'),sha256=pre_identity['sha256'],
        document_uuid=pre_identity['document_uuid'],revision=pre_identity['revision'],document_fingerprint=pre_identity['document_fingerprint'])
    request_wall_source=copy.deepcopy(wall_source)
    # Core ElementId requests use its existing numeric DTO; manifests emit
    # decimal strings to preserve u64 IDs in JavaScript consumers.
    request_wall_source['element_id']=int(request_wall_source['element_id'])
    hidden['scene']['hidden_sources']=[request_wall_source]
    hidden_out=run_request('hidden-wall',hidden)
    hidden_m=load(hidden_out/'scene-manifest.json'); hidden_c=load(hidden_out/'clashes.json')
    assert len(wall_pairs(hidden_c))==3 and hidden_c['report']['stats']['hidden_object_count']>=1
    wall_id=next(k for k,b in hidden_m['source']['objects'].items() if b['source']==wall_source)
    assert wall_id not in hidden_m['normal_image']['visible_ids']
    assert wall_id in hidden_m['clash_image']['visible_ids']
    assert checks.sha(pre_original)==pre_hash

    section = copy.deepcopy(reopen); section['render']['fit']={'kind':'section','section_id':'B'}
    section['render']['width']=960; section['render']['height']=640
    selected_binding = next(b for b in b_after.values() if b['object_id'] in after['normal_image']['visible_ids'])
    selected = selected_binding['source']; section['render']['selected_sources']=[selected]
    section_out=run_request('fit-section-b', section)
    section_m=load(section_out/'scene-manifest.json')
    assert section_m['normal_image']['non_background_pixels']>100
    assert section_m['render_options']['selected_ids']
    assert selected_binding['object_id'] in section_m['normal_image']['visible_ids']
    verify_fit(section_m,section_m['source']['section_bounds']['B'])
    assert section_m['camera']['pose']['target']!=after['camera']['pose']['target']
    foundation=copy.deepcopy(reopen); foundation['scene']['include_geo_context']=False
    foundation['scene']['include_structural']=False; foundation['scene']['include_bim']=False
    foundation['clashes']['explicit_joints']=[]
    fid=next(iter(after['source']['foundation_bounds']))
    foundation['render']['fit']={'kind':'foundation','foundation_id':fid}
    f_out=run_request('fit-foundation',foundation)
    foundation_m=load(f_out/'scene-manifest.json')
    assert foundation_m['normal_image']['non_background_pixels']>100
    verify_fit(foundation_m,foundation_m['source']['foundation_bounds'][fid])
    assert foundation_m['camera']['pose']['target']!=after['camera']['pose']['target']

    bad=copy.deepcopy(requests['before']);bad['batches'][1]['expected_revision']=99
    run_request('reject-revision',bad,False)
    bad=copy.deepcopy(requests['before']);bad['batches'][0]['expected_fingerprint']='1'*64
    run_request('reject-fingerprint',bad,False)
    bad=copy.deepcopy(reopen);bad['project']['revision']=999
    run_request('reject-open-binding',bad,False)
    bad=copy.deepcopy(requests['before']);bad['render']['width']=4097
    run_request('reject-dimensions',bad,False)
    bad=copy.deepcopy(requests['before']);bad['clashes']['tolerance_m']=-1
    run_request('reject-tolerance',bad,False)
    bad=copy.deepcopy(requests['before']);bad['unexpected_field']=True
    run_request('reject-unknown',bad,False)
    bad=copy.deepcopy(requests['before']);bad['clashes']['explicit_joints'][0]['source_node_id']=None
    run_request('reject-unbound-joint',bad,False)
    duplicate=root/'duplicate-request.json'
    with duplicate.open('x',encoding='utf-8') as stream:
        stream.write('{"schema_version":1,'+json.dumps(requests['before'])[1:])
    invoke(['run',duplicate,'--output',root/'reject-duplicate','--source-manifest',manifest],'reject-duplicate',False)
    assert not (root/'reject-duplicate').exists()
    hashes={p.name:checks.sha(p) for p in (root/'after').iterdir() if p.is_file()}
    invoke(['run',root/'after-request.json','--output',root/'after','--source-manifest',manifest],'reject-existing-output',False)
    assert hashes=={p.name:checks.sha(p) for p in (root/'after').iterdir() if p.is_file()}
    assert checks.sha(executable)==exe_hash and checks.sha(manifest)==manifest_hash
    result=dict(status='PASS',executable_sha256=exe_hash,source_manifest_sha256=manifest_hash,
        process_invocations=len(calls),bundle_checks=results,wall_penetrations_before=3,wall_penetrations_after=0,
        changed_a_members=changed_a,unchanged_b_members=len(b_after),same_process_reopen=False,
        byte_identical_reopen=['scene.png','clashes.png','scene-object-ids.bin','clashes-object-ids.bin','plan.svg','project.native.json'],
        hidden_wall_checked=True,fit_section_and_foundation_checked=True,negative_requests_rejected=9,
        source_project_bytes_preserved=True,engineering_approval=False,
        limits='Diagnostic triangle-mesh headless acceptance; no BRep equivalence, engineering approval or native GUI acceptance')
    dump(root/'independent-flow-report.json',result)
    return result

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--executable',type=Path,required=True)
    parser.add_argument('--manifest',type=Path,required=True)
    parser.add_argument('--output',type=Path,required=True)
    args=parser.parse_args()
    print(json.dumps(verify_flow(args.executable.resolve(),args.manifest.resolve(),args.output.resolve()),indent=2))
