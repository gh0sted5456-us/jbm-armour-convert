using System.Numerics;
using V = System.Numerics.Vector3;

record struct Triangle(int A,int B,int C) {
    public V Blend(V[] p,V w)=>p[A]*w.X+p[B]*w.Y+p[C]*w.Z;
}
record struct Hit(Triangle Face,V Weights,V Point,V Normal,float Distance);

// All geometry uses Unreal centimetres. Reverse Unreal's winding for outward normals.
sealed class Surface {
    readonly V[] p;
    readonly Triangle[] faces;
    readonly Node tree;
    sealed record Node(V Min,V Max,int Start,int End,Node? Left,Node? Right) {
        public float Distance2(V q)=>V.DistanceSquared(q,V.Clamp(q,Min,Max));
    }
    public Surface(V[] points, Triangle[] triangles) {
        p=points;
        faces=triangles.Where(t=>V.Cross(p[t.B]-p[t.A],p[t.C]-p[t.A]).LengthSquared()>1e-13f).ToArray();
        tree=Build(0,faces.Length);
    }
    Node Build(int start,int end) {
        V lo=new(float.MaxValue), hi=new(float.MinValue);
        for(int i=start;i<end;i++){
            var (a,b,c)=faces[i];
            lo=V.Min(lo,V.Min(p[a],V.Min(p[b],p[c])));
            hi=V.Max(hi,V.Max(p[a],V.Max(p[b],p[c])));
        }
        if(end-start<=8)return new(lo,hi,start,end,null,null);
        V d=hi-lo;
        int axis=d.X>d.Y ? (d.X>d.Z?0:2) : (d.Y>d.Z?1:2);
        float Center(Triangle t)=>p[t.A][axis]+p[t.B][axis]+p[t.C][axis];
        Array.Sort(faces,start,end-start,Comparer<Triangle>.Create((a,b)=>Center(a).CompareTo(Center(b))));
        int mid=(start+end)/2;
        return new(lo,hi,start,end,Build(start,mid),Build(mid,end));
    }
    // Closest point on a triangle, returning barycentric coordinates also at edges.
    static V Bary(V a,V b,V c,V x) {
        var u=b-a;var v=c-a;
        float d1=V.Dot(u,x-a),d2=V.Dot(v,x-a);
        if(d1<=0 && d2<=0)return V.UnitX;
        float d3=V.Dot(u,x-b),d4=V.Dot(v,x-b);
        if(d3>=0 && d4<=d3)return V.UnitY;
        float vc=d1*d4-d3*d2;
        if(vc<=0 && d1>=0 && d3<=0)return V.Lerp(V.UnitX,V.UnitY,d1/(d1-d3));
        float d5=V.Dot(u,x-c),d6=V.Dot(v,x-c);
        if(d6>=0 && d5<=d6)return V.UnitZ;
        float vb=d5*d2-d1*d6;
        if(vb<=0 && d2>=0 && d6<=0)return V.Lerp(V.UnitX,V.UnitZ,d2/(d2-d6));
        float va=d3*d6-d5*d4;
        if(va<=0 && d4>=d3 && d5>=d6)return V.Lerp(V.UnitY,V.UnitZ,(d4-d3)/(d4-d3+d5-d6));
        return new V(va,vb,vc)/(va+vb+vc);
    }
    public Hit Near(V x) {
        Hit best=default;float d=float.MaxValue;
        Find(tree,x,ref d,ref best);
        return best;
    }
    void Find(Node n,V x,ref float d,ref Hit best) {
        if(n.Left!=null){
            var l=n.Left;var r=n.Right!;
            if(l.Distance2(x)>r.Distance2(x))(l,r)=(r,l);
            if(l.Distance2(x)<d)Find(l,x,ref d,ref best);
            if(r.Distance2(x)<d)Find(r,x,ref d,ref best);
            return;
        }
        for(int i=n.Start;i<n.End;i++){
            var t=faces[i];V a=p[t.A],b=p[t.B],c=p[t.C];
            var w=Bary(a,b,c,x);var q=t.Blend(p,w);
            float ds=V.DistanceSquared(x,q);
            if(ds>=d)continue;
            d=ds;
            var normal=V.Normalize(V.Cross(c-a,b-a));
            best=new(t,w,q,normal,MathF.CopySign(MathF.Sqrt(ds),V.Dot(x-q,normal)));
        }
    }
    // Independent segment/triangle test in both directions; excludes coplanar contact.
    static bool Pierce(V o,V end,V a,V b,V c) {
        V dir=end-o,ab=b-a,ac=c-a,h=V.Cross(dir,ac);
        float det=V.Dot(ab,h);
        if(Math.Abs(det)<1e-8f)return false;
        float u=V.Dot(o-a,h)/det;
        if(u<0||u>1)return false;
        V q=V.Cross(o-a,ab);
        float v=V.Dot(dir,q)/det;
        if(v<0||v+u>1)return false;
        float t=V.Dot(ac,q)/det;
        return t>=0 && t<=1;
    }
    // A face normal alone gives a false sign near concave edges and open seams.
    // Independently test containment along three oblique rays on the full skin.
    public bool Inside(V x) {
        int votes=0;
        foreach(V dir in new V[]{new(413,7,13),new(-19,431,9),new(5,-417,-21)}) {
            int count=0;
            foreach(var t in faces)if(Pierce(x,x+dir,p[t.A],p[t.B],p[t.C]))count++;
            votes+=count%2;
        }
        return votes>=2;
    }
    public bool Crosses(V a,V b,V c)=>Check(tree,V.Min(a,V.Min(b,c)),V.Max(a,V.Max(b,c)),a,b,c);
    bool Check(Node n,V min,V max,V a,V b,V c) {
        if(Vector3.GreaterThanAny(min,n.Max)||Vector3.GreaterThanAny(n.Min,max))return false;
        if(n.Left!=null)return Check(n.Left,min,max,a,b,c)||Check(n.Right!,min,max,a,b,c);
        for(int i=n.Start;i<n.End;i++) {
            var t=faces[i]; V d=p[t.A],e=p[t.B],f=p[t.C];
            if(Pierce(a,b,d,e,f)||Pierce(b,c,d,e,f)||Pierce(c,a,d,e,f)||
                Pierce(d,e,a,b,c)||Pierce(e,f,a,b,c)||Pierce(f,d,a,b,c))return true;
        }
        return false;
    }
}
