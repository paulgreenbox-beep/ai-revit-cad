"""Independent headless bundle checks (Pillow + stdlib; no production algorithm)."""
from __future__ import annotations
import argparse, array, hashlib, json, math, sys
from collections import Counter
from pathlib import Path
from PIL import Image

def sha(path: Path) -> str:
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()

def point(value):
    return [float(value[k]) for k in ('x','y','z')]

def transform(vertex, pose):
    v = [a*b for a,b in zip(point(vertex),point(pose['scale']),strict=True)]
    q = pose['rotation']; u = [q[k] for k in ('x','y','z')]; w = q['w']
    def cross(a,b): return [a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
    uv=cross(u,v); uuv=cross(u,uv)
    return [x+2*w*a+2*b+t for x,a,b,t in zip(v,uv,uuv,point(pose['translation']),strict=True)]

def verify(root: Path, height_a: float, height_b: float):
    receipt=json.loads((root/'execution-receipt.json').read_text())
    manifest=json.loads((root/'scene-manifest.json').read_text())
    clashes=json.loads((root/'clashes.json').read_text())
    assert receipt['execution_status']=='completed'
    assert receipt['renderer']=='bounded_cpu' and receipt['gui_launched'] is False
    assert receipt['gpu_required'] is False and receipt['llm_required'] is False
    assert receipt['engineering_approval'] is False and clashes['engineering_approval'] is False
    assert clashes['bim_brep_equivalence_verified'] is False
    for name,record in receipt['outputs'].items():
        path=root/name
        assert path.is_file() and path.stat().st_size==record['bytes'],name
        assert sha(path)==record['sha256'],name
    source=manifest['source']; objects=source['objects']
    assert source['document_uuid']==receipt['document_uuid']==clashes['document_uuid']
    assert source['document_revision']==receipt['document_revision']==clashes['document_revision']
    assert source['scene_fingerprint']==receipt['scene_fingerprint']==clashes['scene_fingerprint']
    assert manifest['document_fingerprint']==receipt['document_fingerprint']==clashes['document_fingerprint']
    assert sha(root/'project.native.json')==receipt['document_fingerprint']
    assert manifest['camera']['actual_projection']=='orthographic'
    images=[]
    section_pixels={'A':0,'B':0}
    exclusive_member_pixels={'A':0,'B':0}
    for stem,stats_key in [('scene','normal_image'),('clashes','clash_image')]:
        stats=manifest[stats_key]
        with Image.open(root/f'{stem}.png') as image:
            image.load(); rgba=image.convert('RGBA'); width,height=rgba.size
            assert (width,height)==(manifest['render_options']['width'],manifest['render_options']['height'])
            colored=sum(pixel!=(18,25,33,255) for pixel in rgba.getdata())
            assert colored>=100, 'PNG is empty or visually indistinguishable from background'
        ids=array.array('Q');ids.frombytes((root/f'{stem}-object-ids.bin').read_bytes())
        if sys.byteorder!='little':ids.byteswap()
        assert len(ids)==width*height
        counts=Counter(ids);counts.pop(0,None)
        assert sum(counts.values())==stats['non_background_pixels']
        assert set(map(str,counts))==set(map(str,stats['visible_ids']))
        for object_id,count in counts.items():
            binding=objects[str(object_id)]
            assert str(binding['object_id'])==str(object_id)
            assert binding['document_uuid']==receipt['document_uuid']
            assert binding['document_revision']==receipt['document_revision']
            if stem=='scene':
                for section in ('A','B'):
                    if section in binding['sections']:section_pixels[section]+=count
                    if binding['source']['domain']=='structural' and binding['source']['kind']=='member' and set(binding['sections'])=={section}:
                        exclusive_member_pixels[section]+=count
        images.append({'file':f'{stem}.png','sha256':sha(root/f'{stem}.png'),
            'size':[width,height],'colored_pixels':colored,'source_object_pixels':sum(counts.values()),'visible_objects':len(counts)})
    assert section_pixels['A']>=100 and section_pixels['B']>=100, section_pixels
    assert exclusive_member_pixels['A']>=100 and exclusive_member_pixels['B']>=100, exclusive_member_pixels
    geometry={g['object_id']:g for g in manifest['geometry']}
    assert set(geometry)==set(objects)
    for object_id, binding in objects.items():
        mesh=geometry[object_id]; triangles=mesh['local_triangles']
        assert len(triangles)==binding['triangle_count']==mesh['triangle_count']
        vertices=[transform(p,mesh['transform']) for tri in triangles for p in tri]
        assert vertices
        expected=mesh['world_bounds']
        low=[min(v[k] for v in vertices) for k in range(3)]
        high=[max(v[k] for v in vertices) for k in range(3)]
        for measured,want in zip(low+high,point(expected['min'])+point(expected['max']),strict=True):
            assert math.isfinite(measured) and abs(measured-want)<=1e-7,(object_id,measured,want)
    configured=manifest['model_observation']['configured_building']
    sections={s['id']:s for s in configured['building']['sections']}
    assert set(sections)=={'A','B'}
    for key,height in [('A',height_a),('B',height_b)]:
        roof=sections[key]['roof'];assert abs(roof['eave_abs_m']-roof['base_abs_m']-height)<1e-9
        assert abs(roof['base_abs_m']-99.8)<1e-9
    assert sections['A']['roof']['kind']=='GABLE' and sections['B']['roof']['kind']=='MONO_PITCH'
    assert [c['xy_m'] for c in sections['A']['corners']]==[[0,0],[6,0],[6,12],[0,12]]
    assert [c['xy_m'] for c in sections['B']['corners']]==[[6,0],[10,0],[10,12],[6,12]]
    members=configured['generated']['members']
    visible_members={b['source']['semantic_id'] for b in objects.values()
        if b['source']['domain']=='structural' and b['source']['kind']=='member'}
    assert set(members)==visible_members
    assert len(manifest['model_observation']['bim_elements'])==1
    for finding in clashes['findings_with_sources']:
        result=finding['result']
        for side in ('a','b'):
            binding=finding[f'source_{side}']; object_id=result[f'object_{side}']
            assert binding==objects[str(object_id)]
        assert result['classification'] in {'penetration','touching','clearance','separated','intentional_joint','unverified'}
    return {'status':'PASS','scope':'Independent artifact hashes, PNG pixels/ID ownership, transformed bounds and literal fixture inputs; not native or engineering approval',
        'receipt_sha256':sha(root/'execution-receipt.json'),'document_uuid':receipt['document_uuid'],
        'document_revision':receipt['document_revision'],'scene_fingerprint':receipt['scene_fingerprint'],
        'images':images,'section_pixels':section_pixels,'exclusive_member_pixels':exclusive_member_pixels,'scene_objects':len(objects),'structural_members':len(members),
        'classification_counts':clashes['classification_counts']}

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output',type=Path)
    parser.add_argument('--height-a',type=float,default=7.0)
    parser.add_argument('--height-b',type=float,default=4.2)
    parser.add_argument('--report',type=Path,required=True)
    args=parser.parse_args();result=verify(args.output,args.height_a,args.height_b)
    with args.report.open('x',encoding='utf-8') as stream:json.dump(result,stream,indent=2)
    print(json.dumps(result,indent=2))
