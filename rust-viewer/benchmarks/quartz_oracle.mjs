// Independent coordinate oracle for the pinned COD 1011172 quartz fixture.
// No dependency on the Rust CIF parser, serializer or supercell arithmetic.
import assert from 'node:assert/strict';

export function verifyQuartz2x2(raw) {
  const field=key=>Number(raw.match(new RegExp('^'+key+' (\\S+)','m'))?.[1]);
  const approx=(actual,expected,tolerance=1e-10)=>
    assert(Math.abs(actual-expected)<=tolerance,JSON.stringify({actual,expected,tolerance}));
  const fields={
    _cell_length_a:9.826,_cell_length_b:9.826,_cell_length_c:5.405,
    _cell_angle_alpha:90,_cell_angle_beta:90,_cell_angle_gamma:120,_space_group_IT_number:1,
  };
  for (const [key,value] of Object.entries(fields)) approx(field(key),value);
  const volume=field('_cell_length_a')*field('_cell_length_b')*field('_cell_length_c')*Math.sin(2*Math.PI/3);
  approx(volume,451.939030454,1e-8);
  const rows=raw.split(/\r?\n/).filter(x=>/^(Si|O)[0-9]+ /.test(x)).map(x=>x.split(/ +/));
  assert.equal(rows.length,36);

  // Explicit operations in the original CIF; the first three are the
  // representatives of the rounded Si special position.
  const ops=[
    (x,y,z)=>[x,y,z],(x,y,z)=>[-y,x-y,1/3+z],(x,y,z)=>[y-x,-x,2/3+z],
    (x,y,z)=>[y,x,-z],(x,y,z)=>[-x,y-x,1/3-z],(x,y,z)=>[x-y,-y,2/3-z],
  ];
  const expected=[];
  const wrap=x=>x-Math.floor(x);
  for (const [ty,p,n] of [['Si4+',[.465,0,.3333],3],['O2-',[.415,.272,.213],6]]) {
    for (const op of ops.slice(0,n)) for (let i=0;i<2;i++) for (let j=0;j<2;j++) {
      const [x,y,z]=op(...p).map(wrap);
      expected.push([ty,[(x+i)/2,(y+j)/2,z]]);
    }
  }
  for (const [_,type,x,y,z,occupancy] of rows) {
    assert.equal(Number(occupancy),1);
    const actual=[x,y,z].map(Number);
    const i=expected.findIndex(([ty,ref])=>ty===type&&ref.every((v,k)=>Math.abs(v-actual[k])<1e-10));
    assert(i>=0,JSON.stringify({type,actual}));
    expected.splice(i,1);
  }
  assert.equal(expected.length,0);
  return volume;
}
